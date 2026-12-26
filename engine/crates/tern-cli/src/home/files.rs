//! What the file explorer of Home shows: folders, the places to start from and the user's projects.
//!
//! Home is part of `tern` and lists what the user browses, as any file browser does. Nothing it looks at
//! is given to the programs it opens, and no permission is saved.

use std::io;
use std::path::{Path, PathBuf};

/// Most entries of one folder that are shown.
pub const MOST_ENTRIES: usize = 5000;
/// Most projects that are remembered.
const MOST_PROJECTS: usize = 200;
/// The file of the data folder that keeps the projects.
const STORE: &str = "home.toml";

/// What an entry of a folder is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Kind {
    /// A folder with a `tern.toml`.
    Project,
    Folder,
    File,
}

impl Kind {
    pub fn name(self) -> &'static str {
        match self {
            Kind::Project => "project",
            Kind::Folder => "folder",
            Kind::File => "file",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    /// The name as it is, to open it with.
    pub name: String,
    /// The name as it can be written on the screen.
    pub shown: String,
    pub kind: Kind,
    /// Bytes, for a file.
    pub size: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Listing {
    /// The folder, links followed.
    pub folder: PathBuf,
    pub entries: Vec<Entry>,
    /// Entries that are not shown: names that are not text, and those over the limit.
    pub left_out: usize,
    /// Hidden entries that were not asked for.
    pub hidden: usize,
}

/// A character that would disguise a name or move what is written after it.
fn disguises(c: char) -> bool {
    c.is_control()
        || matches!(
            c,
            '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}' | '\u{feff}'
        )
}

/// A name, or a path, as it can be written on the screen.
pub fn shown(name: &str) -> String {
    let text: String = name
        .chars()
        .map(|c| if disguises(c) { '?' } else { c })
        .collect();
    if text.trim().is_empty() {
        "?".to_string()
    } else {
        text
    }
}

/// Whether a folder has a `tern.toml`. A link counts and is not followed: it may lead anywhere.
pub fn is_project(folder: &Path) -> bool {
    std::fs::symlink_metadata(folder.join("tern.toml")).is_ok_and(|m| m.is_file() || m.is_symlink())
}

/// Whether the system hides an entry: a name that starts with a dot, or on Windows the attribute.
fn is_hidden(entry: &std::fs::DirEntry) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const HIDDEN: u32 = 0x2;
        if entry
            .metadata()
            .is_ok_and(|m| m.file_attributes() & HIDDEN != 0)
        {
            return true;
        }
    }
    entry.file_name().as_encoded_bytes().starts_with(b".")
}

/// The entry of one name. A link is what it leads to, unless that is another computer: then nothing is
/// asked of it, and it is shown as a file of no size.
fn entry(folder: &Path, name: String, is_folder: Option<bool>) -> Entry {
    let path = folder.join(&name);
    let linked = is_folder.is_none();
    let found = if linked {
        te_api::permissions::real_place(&path).and_then(std::fs::metadata)
    } else {
        std::fs::symlink_metadata(&path)
    };
    let (kind, size) = match found {
        Ok(found) if found.is_dir() => {
            let kind = if is_project(&path) {
                Kind::Project
            } else {
                Kind::Folder
            };
            (kind, 0)
        }
        Ok(found) => (Kind::File, found.len()),
        Err(_) => (Kind::File, 0),
    };
    Entry {
        shown: shown(&name),
        name,
        kind,
        size,
    }
}

/// Lists a folder: projects and folders first, then files, each by name without regard to case. Hidden
/// entries are listed only if `hidden_too`.
pub fn list(folder: &Path, hidden_too: bool) -> io::Result<Listing> {
    let folder = te_api::permissions::real_place(folder)?;
    if !folder.is_dir() {
        return Err(io::Error::new(
            io::ErrorKind::NotADirectory,
            "it is not a folder",
        ));
    }
    let mut left_out = 0;
    let mut hidden = 0;
    // The kind of each, without looking at it: `None` for a link.
    let mut names: Vec<(String, Option<bool>)> = Vec::new();
    for found in std::fs::read_dir(&folder)? {
        let Ok(found) = found else {
            left_out += 1;
            continue;
        };
        if !hidden_too && is_hidden(&found) {
            hidden += 1;
            continue;
        }
        let is_folder = match found.file_type() {
            Ok(kind) if kind.is_symlink() => None,
            Ok(kind) => Some(kind.is_dir()),
            Err(_) => Some(false),
        };
        match found.file_name().into_string() {
            Ok(name) => names.push((name, is_folder)),
            Err(_) => left_out += 1,
        }
    }
    names.sort_by_cached_key(|(name, is_folder)| {
        (*is_folder != Some(true), name.to_lowercase(), name.clone())
    });
    if names.len() > MOST_ENTRIES {
        left_out += names.len() - MOST_ENTRIES;
        names.truncate(MOST_ENTRIES);
    }
    let mut entries: Vec<Entry> = names
        .into_iter()
        .map(|(name, is_folder)| entry(&folder, name, is_folder))
        .collect();
    // Links are known to be folders only now.
    entries.sort_by_cached_key(|e| (e.kind == Kind::File, e.name.to_lowercase(), e.name.clone()));
    Ok(Listing {
        folder,
        entries,
        left_out,
        hidden,
    })
}

/// The user's home folder.
fn home_dir() -> Option<PathBuf> {
    let set = |name| std::env::var_os(name).filter(|v| !v.is_empty());
    let home = if cfg!(windows) {
        set("USERPROFILE").or_else(|| set("HOME"))
    } else {
        set("HOME")
    };
    home.map(PathBuf::from)
}

/// The drives of a mask of Windows' `GetLogicalDrives`. A and B are floppy drives, which take long to
/// answer.
fn drives(mask: u32) -> impl Iterator<Item = (String, PathBuf)> {
    ('A'..='Z')
        .enumerate()
        .skip(2)
        .filter(move |(bit, _)| mask & (1 << bit) != 0)
        .map(|(_, letter)| {
            (
                format!("Drive {letter}:"),
                PathBuf::from(format!("{letter}:\\")),
            )
        })
}

/// The mask of the drives there are. Asking for it touches none of them: a network drive whose computer is
/// gone takes long to say so.
fn drive_mask() -> u32 {
    #[cfg(windows)]
    {
        // SAFETY: a function without arguments.
        unsafe { windows_sys::Win32::Storage::FileSystem::GetLogicalDrives() }
    }
    #[cfg(not(windows))]
    {
        0
    }
}

/// The folders to jump to: a name and a path for each.
pub fn places(start: Option<&Path>) -> Vec<(String, PathBuf)> {
    places_of(start, home_dir(), cfg!(windows), drive_mask())
}

fn places_of(
    start: Option<&Path>,
    home: Option<PathBuf>,
    windows: bool,
    mask: u32,
) -> Vec<(String, PathBuf)> {
    let mut places: Vec<(String, PathBuf)> = Vec::new();
    let mut add = |name: &str, path: PathBuf| {
        if path.is_dir() && !places.iter().any(|(_, known)| *known == path) {
            places.push((name.to_string(), path));
        }
    };
    if let Some(start) = start {
        add("Where Tern Home started", start.to_path_buf());
    }
    if let Some(home) = home {
        add("Home folder", home.clone());
        for name in [
            "Desktop",
            "Documents",
            "Downloads",
            "Pictures",
            "Music",
            "Videos",
        ] {
            add(name, home.join(name));
            // On Windows some of these are often kept in the folder of OneDrive.
            if windows {
                add(
                    &format!("{name} (OneDrive)"),
                    home.join("OneDrive").join(name),
                );
            }
        }
    }
    if windows {
        places.extend(drives(mask));
    } else {
        add("Root of the disk", PathBuf::from("/"));
    }
    places
}

/// The projects the user added, kept in the data folder.
pub struct Projects {
    file: Option<PathBuf>,
}

impl Projects {
    pub fn new(data_dir: Option<PathBuf>) -> Projects {
        Projects {
            file: data_dir.map(|dir| dir.join(STORE)),
        }
    }

    fn read(&self) -> Result<Vec<String>, String> {
        let Some(file) = &self.file else {
            return Ok(Vec::new());
        };
        let text = match std::fs::read_to_string(file) {
            Ok(text) => text,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(format!("The list of projects cannot be read: {e}.")),
        };
        let damaged = || format!("The list of projects ({}) is damaged.", file.display());
        let table: toml::Table = text.parse().map_err(|_| damaged())?;
        let list = table
            .get("projects")
            .and_then(toml::Value::as_array)
            .ok_or_else(damaged)?;
        Ok(list
            .iter()
            .filter_map(toml::Value::as_str)
            .map(str::to_string)
            .take(MOST_PROJECTS)
            .collect())
    }

    /// The folders, in the order they were added. An unreadable file gives none.
    pub fn list(&self) -> Vec<String> {
        self.read().unwrap_or_else(|error| {
            tracing::warn!("{error}");
            Vec::new()
        })
    }

    fn write(&self, projects: Vec<String>) -> Result<(), String> {
        let Some(file) = &self.file else {
            return Err("There is no user folder to keep the list in.".to_string());
        };
        let mut table = toml::Table::new();
        table.insert(
            "projects".to_string(),
            toml::Value::Array(projects.into_iter().map(toml::Value::String).collect()),
        );
        let failed = |e: io::Error| format!("The list of projects cannot be saved: {e}.");
        if let Some(folder) = file.parent() {
            std::fs::create_dir_all(folder).map_err(failed)?;
        }
        // Whole or not at all.
        let temporary = file.with_extension(format!("toml.{}", std::process::id()));
        std::fs::write(&temporary, table.to_string()).map_err(failed)?;
        std::fs::rename(&temporary, file).map_err(|e| {
            let _ = std::fs::remove_file(&temporary);
            failed(e)
        })
    }

    /// Adds a folder that has a `tern.toml`. A list that cannot be read is not written over.
    pub fn add(&self, folder: &Path) -> Result<(), String> {
        if !is_project(folder) {
            return Err("That folder has no tern.toml: it is not a project.".to_string());
        }
        let folder = te_api::permissions::real_place(folder)
            .map_err(|e| format!("Cannot use that folder: {e}."))?;
        let folder = folder
            .to_str()
            .ok_or("That folder's name is not text.")?
            .to_string();
        let mut projects = self.read()?;
        if !projects.contains(&folder) {
            if projects.len() >= MOST_PROJECTS {
                return Err("There are too many projects in the list.".to_string());
            }
            projects.push(folder);
            self.write(projects)?;
        }
        Ok(())
    }

    /// Forgets a folder. Its files are not touched.
    pub fn remove(&self, folder: &str) -> Result<(), String> {
        let mut projects = self.read()?;
        projects.retain(|known| known != folder);
        self.write(projects)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("tern-home-files-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn folders_come_first_and_projects_are_told_apart() {
        let dir = folder("list");
        std::fs::write(dir.join("b.txt"), "12345").unwrap();
        std::fs::write(dir.join("A.txt"), "").unwrap();
        std::fs::create_dir(dir.join("zoo")).unwrap();
        std::fs::create_dir(dir.join("game")).unwrap();
        std::fs::write(dir.join("game/tern.toml"), "").unwrap();
        let listing = list(&dir, false).unwrap();
        let found: Vec<(&str, Kind, u64)> = listing
            .entries
            .iter()
            .map(|e| (e.name.as_str(), e.kind, e.size))
            .collect();
        assert_eq!(
            found,
            [
                ("game", Kind::Project, 0),
                ("zoo", Kind::Folder, 0),
                ("A.txt", Kind::File, 0),
                ("b.txt", Kind::File, 5),
            ]
        );
        assert_eq!(listing.left_out, 0);
        assert!(list(&dir.join("b.txt"), false).is_err());
        assert!(list(&dir.join("missing"), false).is_err());
        std::fs::write(dir.join(".secret"), "").unwrap();
        let listing = list(&dir, false).unwrap();
        assert_eq!((listing.entries.len(), listing.hidden), (4, 1));
        let listing = list(&dir, true).unwrap();
        assert_eq!((listing.entries.len(), listing.hidden), (5, 0));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn hostile_names_are_written_harmlessly_and_links_are_followed() {
        use std::os::unix::ffi::OsStrExt;
        let dir = folder("hostile");
        let evil = "a\x1b[2J\n\u{202e}gpj.exe";
        std::fs::write(dir.join(evil), "").unwrap();
        std::fs::write(dir.join(std::ffi::OsStr::from_bytes(b"\xff")), "").unwrap();
        std::fs::create_dir(dir.join("real")).unwrap();
        std::os::unix::fs::symlink("real", dir.join("shortcut")).unwrap();
        std::os::unix::fs::symlink("nowhere", dir.join("broken")).unwrap();
        // A link to another computer is not looked at.
        std::os::unix::fs::symlink("//host.invalid/share", dir.join("away")).unwrap();
        let listing = list(&dir, false).unwrap();
        assert_eq!(listing.left_out, 1);
        let find = |name: &str| listing.entries.iter().find(|e| e.name == name).unwrap();
        assert_eq!(find(evil).shown, "a?[2J??gpj.exe");
        assert_eq!(find("shortcut").kind, Kind::Folder);
        assert_eq!(find("broken").kind, Kind::File);
        assert_eq!(find("away").kind, Kind::File);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn projects_are_remembered_and_a_damaged_list_is_left_alone() {
        let dir = folder("projects");
        let game = dir.join("my game é");
        std::fs::create_dir(&game).unwrap();
        let projects = Projects::new(Some(dir.join("data")));
        assert_eq!(projects.list(), Vec::<String>::new());
        assert!(projects.add(&game).unwrap_err().contains("no tern.toml"));
        std::fs::write(game.join("tern.toml"), "").unwrap();
        projects.add(&game).unwrap();
        projects.add(&game).unwrap();
        let listed = projects.list();
        assert_eq!(listed.len(), 1);
        assert!(listed[0].ends_with("my game é"), "{listed:?}");
        projects.remove(&listed[0]).unwrap();
        assert!(projects.list().is_empty() && game.join("tern.toml").is_file());

        std::fs::write(dir.join("data").join(STORE), "not toml [").unwrap();
        assert!(projects.add(&game).unwrap_err().contains("damaged"));
        assert_eq!(
            std::fs::read_to_string(dir.join("data").join(STORE)).unwrap(),
            "not toml ["
        );
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn places_name_the_folders_of_onedrive_apart_and_drives_are_not_asked() {
        let home = folder("places");
        for name in ["Documents", "OneDrive/Documents", "OneDrive/Desktop"] {
            std::fs::create_dir_all(home.join(name)).unwrap();
        }
        // Drives A, C and Z: none of them has to exist here, since none is looked at.
        let mask = 1 | 1 << 2 | 1 << 25;
        let names: Vec<String> = places_of(None, Some(home.clone()), true, mask)
            .into_iter()
            .map(|(name, _)| name)
            .collect();
        assert_eq!(
            names,
            [
                "Home folder",
                "Desktop (OneDrive)",
                "Documents",
                "Documents (OneDrive)",
                "Drive C:",
                "Drive Z:",
            ]
        );
        std::fs::remove_dir_all(home).unwrap();
    }
}
