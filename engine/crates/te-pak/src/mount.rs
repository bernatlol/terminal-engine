//! The files of the game that runs from a pak.
//!
//! A mounted pak stands for the files of one folder, the game folder, which is where the game also
//! writes. Nothing is unpacked ahead of time:
//!
//! - code (the script and what it imports) comes from the pak and from nowhere else;
//! - any other file that is on disk in the game folder is what the game wrote there, and it wins over
//!   the one in the pak;
//! - writing to a file of the pak copies it to the game folder first;
//! - what has to be a file of its own, for a program or a decoder to open, is copied to `.cache` in
//!   the game folder.

use std::collections::BTreeSet;
use std::ffi::OsString;
use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};
use std::sync::OnceLock;
use std::time::SystemTime;

use crate::{BUILD_INFO, Pak};

/// Where the copies of files that must be files of their own go, in the game folder.
const CACHE: &str = ".cache";

/// What is at a path.
#[derive(Debug, Clone, Copy)]
pub struct Metadata {
    pub is_file: bool,
    pub is_dir: bool,
    pub len: u64,
    pub modified: Option<SystemTime>,
}

impl From<fs::Metadata> for Metadata {
    fn from(found: fs::Metadata) -> Self {
        Metadata {
            is_file: found.is_file(),
            is_dir: found.is_dir(),
            len: found.len(),
            modified: found.modified().ok(),
        }
    }
}

/// A pak and the folder it is mounted on.
#[derive(Debug)]
pub struct Game {
    root: PathBuf,
    pak: Pak,
    /// The `.ternpak` or the program that the pak came in.
    file: PathBuf,
}

static GAME: OnceLock<Game> = OnceLock::new();

/// Mounts `pak`, which came in `file`, on the folder `root`, for the rest of the process. `false`
/// when another one is mounted already.
pub fn mount(root: PathBuf, pak: Pak, file: PathBuf) -> bool {
    GAME.set(Game::new(root, pak, file)).is_ok()
}

/// The game that is mounted.
pub fn game() -> Option<&'static Game> {
    GAME.get()
}

/// `path` without the prefix that Windows puts on canonical paths, so that a path is spelled as
/// the game folder is, on a share of the network too.
fn plain(path: PathBuf) -> PathBuf {
    let Some(rest) = path.to_str().and_then(|text| text.strip_prefix(r"\\?\")) else {
        return path;
    };
    match rest.strip_prefix(r"UNC\") {
        Some(share) => PathBuf::from(format!(r"\\{share}")),
        None => PathBuf::from(rest),
    }
}

/// Whether two names of files of this system are the same.
fn same(a: &std::ffi::OsStr, b: &std::ffi::OsStr) -> bool {
    if cfg!(windows) {
        a.to_string_lossy().to_lowercase() == b.to_string_lossy().to_lowercase()
    } else {
        a == b
    }
}

fn not_found() -> io::Error {
    io::Error::from(io::ErrorKind::NotFound)
}

impl Game {
    /// A pak over a folder, without mounting it.
    pub fn new(root: PathBuf, pak: Pak, file: PathBuf) -> Self {
        Game {
            root: plain(root),
            pak,
            file,
        }
    }

    /// The game folder.
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// The `.ternpak` or the program that the game came in.
    pub fn file(&self) -> &Path {
        &self.file
    }

    pub fn pak(&self) -> &Pak {
        &self.pak
    }

    /// The name that `path` would have in the pak, if it is in the game folder: `""` for the folder
    /// itself. A relative path is of the current folder.
    pub fn name_of(&self, path: &Path) -> Option<String> {
        if path.as_os_str().is_empty() {
            return None;
        }
        let path = plain(std::path::absolute(path).ok()?);
        let mut parts: Vec<Component> = Vec::new();
        for part in path.components() {
            match part {
                Component::CurDir => {}
                Component::ParentDir => {
                    if matches!(parts.last(), Some(Component::Normal(_))) {
                        parts.pop();
                    }
                }
                part => parts.push(part),
            }
        }
        let mut parts = parts.into_iter();
        for wanted in self.root.components() {
            if !same(parts.next()?.as_os_str(), wanted.as_os_str()) {
                return None;
            }
        }
        let rest: Option<Vec<&str>> = parts.map(|part| part.as_os_str().to_str()).collect();
        let name = rest?.join("/");
        // The copies and the notes of the build are not files of the game.
        let hidden = name == BUILD_INFO || name.split('/').next() == Some(CACHE);
        (!hidden).then_some(name)
    }

    /// The file of the pak that `path` names.
    fn packed(&self, path: &Path) -> Option<String> {
        let name = self.name_of(path)?;
        self.pak.find(&name).map(str::to_string)
    }

    fn packed_folder(&self, path: &Path) -> Option<String> {
        self.name_of(path).filter(|name| self.pak.is_folder(name))
    }

    pub fn metadata(&self, path: &Path) -> io::Result<Metadata> {
        let error = match fs::metadata(path) {
            Ok(found) => return Ok(found.into()),
            Err(error) => error,
        };
        let packed = |is_file, len| Metadata {
            is_file,
            is_dir: !is_file,
            len,
            modified: fs::metadata(&self.file).and_then(|m| m.modified()).ok(),
        };
        if let Some(name) = self.packed(path) {
            return Ok(packed(true, self.pak.size(&name).unwrap_or(0)));
        }
        match self.packed_folder(path) {
            Some(_) => Ok(packed(false, 0)),
            None => Err(error),
        }
    }

    pub fn read(&self, path: &Path) -> io::Result<Vec<u8>> {
        if fs::metadata(path).is_err()
            && let Some(name) = self.packed(path)
        {
            return self.pak.read(&name);
        }
        fs::read(path)
    }

    pub fn list(&self, path: &Path) -> io::Result<Vec<OsString>> {
        let Some(folder) = self.packed_folder(path) else {
            return list_disk(path);
        };
        let mut names: BTreeSet<OsString> = match list_disk(path) {
            Ok(names) => names.into_iter().collect(),
            Err(e) if e.kind() == io::ErrorKind::NotFound => BTreeSet::new(),
            Err(e) => return Err(e),
        };
        names.extend(self.pak.children(&folder).into_iter().map(OsString::from));
        if folder.is_empty() {
            names.remove(&OsString::from(CACHE));
            names.remove(&OsString::from(BUILD_INFO));
        }
        Ok(names.into_iter().collect())
    }

    /// The file to open to read `path`: itself, or for a file that is only in the pak, a copy.
    pub fn real(&self, path: &Path) -> io::Result<PathBuf> {
        if fs::metadata(path).is_ok() {
            return Ok(path.to_path_buf());
        }
        let Some(name) = self.packed(path) else {
            return Ok(path.to_path_buf());
        };
        let size = self.pak.size(&name).unwrap_or(0);
        let crc = self.pak.crc(&name).unwrap_or(0);
        // `name` passed the checks of the pak: it has no `..` and no drive.
        let file_name = name.rsplit('/').next().unwrap_or(&name);
        let folder = self.root.join(CACHE).join(format!("{crc:08x}-{size}"));
        let copy = folder.join(file_name);
        let bytes = self.pak.read(&name)?;
        // An old copy is used only if it is the same: one may be in use and not to be replaced.
        if !fs::read(&copy).is_ok_and(|there| there == bytes) {
            fs::create_dir_all(&folder)?;
            write_whole(&copy, &bytes)?;
        }
        Ok(copy)
    }

    /// Whether `path` is only in the pak, so that it cannot be removed or renamed.
    pub fn only_packed(&self, path: &Path) -> bool {
        fs::symlink_metadata(path).is_err()
            && (self.packed(path).is_some() || self.packed_folder(path).is_some())
    }

    /// Makes on disk the folders above `path` that are in the pak, before something is written there.
    pub fn prepare_parent(&self, path: &Path) -> io::Result<()> {
        let Some(name) = self.name_of(path) else {
            return Ok(());
        };
        match name.rsplit_once('/') {
            Some((parent, _)) if self.pak.is_folder(parent) => {
                fs::create_dir_all(self.root.join(parent))
            }
            _ => Ok(()),
        }
    }

    /// Before `path` is changed: a file that is only in the pak is copied to the game folder, and a
    /// folder of the pak is made there.
    pub fn prepare_write(&self, path: &Path) -> io::Result<()> {
        self.prepare_parent(path)?;
        if fs::symlink_metadata(path).is_ok() {
            return Ok(());
        }
        if let Some(name) = self.packed(path) {
            write_whole(path, &self.pak.read(&name)?)
        } else if self.packed_folder(path).is_some() {
            fs::create_dir_all(path)
        } else {
            Ok(())
        }
    }
}

/// Writes a file whole or not at all.
fn write_whole(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut temporary = path.as_os_str().to_os_string();
    temporary.push(format!(".{}.tmp", std::process::id()));
    fs::write(&temporary, bytes)?;
    fs::rename(&temporary, path).inspect_err(|_| {
        let _ = fs::remove_file(&temporary);
    })
}

fn list_disk(path: &Path) -> io::Result<Vec<OsString>> {
    fs::read_dir(path)?
        .map(|entry| entry.map(|e| e.file_name()))
        .collect()
}

/// What is at `path`.
pub fn metadata(path: impl AsRef<Path>) -> io::Result<Metadata> {
    match game() {
        Some(game) => game.metadata(path.as_ref()),
        None => fs::metadata(path).map(Metadata::from),
    }
}

pub fn is_file(path: impl AsRef<Path>) -> bool {
    metadata(path).is_ok_and(|m| m.is_file)
}

pub fn is_dir(path: impl AsRef<Path>) -> bool {
    metadata(path).is_ok_and(|m| m.is_dir)
}

pub fn exists(path: impl AsRef<Path>) -> bool {
    metadata(path).is_ok()
}

/// The contents of a file.
pub fn read(path: impl AsRef<Path>) -> io::Result<Vec<u8>> {
    match game() {
        Some(game) => game.read(path.as_ref()),
        None => fs::read(path),
    }
}

/// The names in a folder, in no particular order.
pub fn list(path: impl AsRef<Path>) -> io::Result<Vec<OsString>> {
    match game() {
        Some(game) => game.list(path.as_ref()),
        None => list_disk(path.as_ref()),
    }
}

/// The file to open to read `path`, for what needs a file of its own.
pub fn real(path: impl AsRef<Path>) -> io::Result<PathBuf> {
    match game() {
        Some(game) => game.real(path.as_ref()),
        None => Ok(path.as_ref().to_path_buf()),
    }
}

/// Whether `path` is in the folder of the mounted game, packed or not.
pub fn is_packed(path: impl AsRef<Path>) -> bool {
    game().is_some_and(|game| game.name_of(path.as_ref()).is_some())
}

/// Whether there is code at `path`: in the game folder only what the pak holds counts, and capital
/// letters matter on every system.
pub fn code_is_file(path: impl AsRef<Path>) -> bool {
    let path = path.as_ref();
    match game().and_then(|game| game.name_of(path).map(|name| (game, name))) {
        Some((game, name)) => game.pak.has_file(&name),
        None => path.is_file(),
    }
}

/// The code at `path`, under the rule of [`code_is_file`].
pub fn code_read(path: impl AsRef<Path>) -> io::Result<Vec<u8>> {
    let path = path.as_ref();
    match game().and_then(|game| game.name_of(path).map(|name| (game, name))) {
        Some((game, name)) if game.pak.has_file(&name) => game.pak.read(&name),
        Some(_) => Err(not_found()),
        None => fs::read(path),
    }
}

/// Whether `path` is a file or folder that only the pak has.
pub fn only_packed(path: impl AsRef<Path>) -> bool {
    game().is_some_and(|game| game.only_packed(path.as_ref()))
}

/// [`Game::prepare_parent`] for the mounted game.
pub fn prepare_parent(path: impl AsRef<Path>) -> io::Result<()> {
    game().map_or(Ok(()), |game| game.prepare_parent(path.as_ref()))
}

/// [`Game::prepare_write`] for the mounted game.
pub fn prepare_write(path: impl AsRef<Path>) -> io::Result<()> {
    game().map_or(Ok(()), |game| game.prepare_write(path.as_ref()))
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use super::*;
    use crate::Writer;

    #[test]
    fn canonical_paths_of_windows_are_spelled_as_the_game_folder_is() {
        for (canonical, ordinary) in [
            (r"\\?\C:\a\b", r"C:\a\b"),
            (r"\\?\UNC\host\share\a", r"\\host\share\a"),
            (r"\\host\share\a", r"\\host\share\a"),
            ("/a/b", "/a/b"),
        ] {
            assert_eq!(plain(PathBuf::from(canonical)).to_str(), Some(ordinary));
        }
    }

    /// Only the text of the paths is looked at: no server is asked for.
    #[cfg(windows)]
    #[test]
    fn a_game_folder_on_a_share_is_found_by_its_canonical_paths() {
        let file = std::env::temp_dir().join(format!("te-pak-share-{}", std::process::id()));
        let mut writer = Writer::new(Cursor::new(Vec::new()));
        writer.add("data/a.txt", b"a").unwrap();
        fs::write(&file, writer.finish().unwrap().into_inner()).unwrap();
        let root = PathBuf::from(r"\\host.invalid\share\game");
        let game = Game::new(root, Pak::open(&file).unwrap(), file.clone());
        for path in [
            r"\\?\UNC\host.invalid\share\game\data\a.txt",
            r"\\host.invalid\share\game\data\a.txt",
            r"\\HOST.invalid\Share\game/data/a.txt",
        ] {
            let name = game.name_of(Path::new(path));
            assert_eq!(name.as_deref(), Some("data/a.txt"), "{path}");
        }
        assert_eq!(
            game.name_of(Path::new(r"\\?\UNC\host.invalid\other\game")),
            None
        );
        drop(game);
        fs::remove_file(file).unwrap();
    }

    #[test]
    fn the_folder_shows_the_pak_and_what_was_written_wins() {
        let base = std::env::temp_dir().join(format!("te-pak-mount-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let root = base.join("game");
        fs::create_dir_all(&root).unwrap();
        let mut writer = Writer::new(Cursor::new(Vec::new()));
        for (name, text) in [("data/scores.txt", "shipped"), ("main.tern", "x = 1\n")] {
            writer.add(name, text.as_bytes()).unwrap();
        }
        let file = base.join("game.ternpak");
        fs::write(&file, writer.finish().unwrap().into_inner()).unwrap();
        let game = Game::new(root.clone(), Pak::open(&file).unwrap(), file);

        let scores = root.join("data/scores.txt");
        assert_eq!(
            game.name_of(&scores).as_deref(),
            Some("data/scores.txt"),
            "a path of the folder"
        );
        assert_eq!(
            game.name_of(&root.join("data/../main.tern")).as_deref(),
            Some("main.tern")
        );
        assert_eq!(game.name_of(&base.join("other")), None);
        assert_eq!(game.name_of(&root.join("../other")), None);
        assert_eq!(game.name_of(&root.join(".cache/x")), None);

        assert_eq!(game.read(&scores).unwrap(), b"shipped");
        assert!(game.metadata(&scores).unwrap().is_file && game.only_packed(&scores));
        assert!(game.metadata(&root.join("data")).unwrap().is_dir);
        assert!(game.metadata(&root.join("none")).is_err());

        // A copy to be opened, which the list does not show.
        let copy = game.real(&scores).unwrap();
        assert!(copy.starts_with(root.join(CACHE)));
        assert_eq!(fs::read(&copy).unwrap(), b"shipped");
        fs::write(&copy, "changed").unwrap();
        assert_eq!(fs::read(game.real(&scores).unwrap()).unwrap(), b"shipped");
        assert_eq!(game.list(&root).unwrap(), ["data", "main.tern"]);

        game.prepare_write(&scores).unwrap();
        assert_eq!(fs::read(&scores).unwrap(), b"shipped");
        fs::write(&scores, "mine").unwrap();
        assert_eq!(game.read(&scores).unwrap(), b"mine");
        assert_eq!(game.real(&scores).unwrap(), scores);
        assert!(!game.only_packed(&scores));
        game.prepare_parent(&root.join("data/new.txt")).unwrap();
        fs::write(root.join("data/new.txt"), "new").unwrap();
        assert_eq!(
            game.list(&root.join("data")).unwrap(),
            ["new.txt", "scores.txt"]
        );
        // Windows removes no file that is open.
        drop(game);
        fs::remove_dir_all(base).unwrap();
    }
}
