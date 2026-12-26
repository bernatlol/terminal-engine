//! A `.ternpak`: a zip file with the files of a project.
//!
//! A pak may come from anyone. Everything in it is checked when it is opened, and no file of it is
//! ever written out under a name it chooses: a name that would mean something else on disk, on any
//! system, refuses the whole pak.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs::File;
use std::io::{self, BufReader, Read, Seek, SeekFrom, Write};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, DateTime, ZipArchive, ZipWriter};

use crate::PakError;

/// The entry that `tern build` adds to say what the pak is. It is not a file of the game.
pub const BUILD_INFO: &str = ".tern-build.toml";
/// Largest file of a pak, unpacked.
pub const MAX_FILE: u64 = 256 * 1024 * 1024;
/// Most that all the files of a pak take, unpacked.
pub const MAX_TOTAL: u64 = 2 * 1024 * 1024 * 1024;
/// Most files of a pak.
pub const MAX_FILES: usize = 20_000;
/// Longest name of a file of a pak, in bytes.
const MAX_NAME: usize = 1024;
/// Most folders and file that a name goes through: `a/b/c.png` is three.
const MAX_DEPTH: usize = 32;
/// Most that the names of all the entries of a pak take together, in bytes. With [`MAX_DEPTH`] it
/// bounds the memory that the list of files and folders takes, which the size of the pak does not.
pub const MAX_NAMES: usize = 2 * 1024 * 1024;
/// Most that is read of a file to get the list of what is in it. The whole list is kept in memory
/// before anything can be said about it, and a pak of the most files takes a quarter of this.
const MAX_LIST: u64 = 16 * 1024 * 1024;

/// Whether `name`, with `/` between folders, can be the name of a file of a pak: one that stays
/// inside the folder of the game and means the same on Windows and Linux. The error says why not.
pub fn check_name(name: &str) -> Result<(), &'static str> {
    if name.is_empty() || name.len() > MAX_NAME {
        return Err("the name is empty or too long");
    }
    if name.split('/').count() > MAX_DEPTH {
        return Err("it is more than 32 folders deep");
    }
    for part in name.split('/') {
        if part.is_empty() {
            return Err("it is an absolute path or has an empty folder name");
        }
        if part == "." || part == ".." {
            return Err("it has `.` or `..` in it");
        }
        if part
            .chars()
            .any(|c| c.is_control() || r#"\<>:"|?*"#.contains(c))
        {
            return Err("it has a character that Windows does not allow in names");
        }
        if part.ends_with(['.', ' ']) {
            return Err("Windows does not allow a name that ends in a dot or a space");
        }
        if is_device(part) {
            return Err("Windows keeps this name for a device");
        }
    }
    Ok(())
}

/// Whether Windows reads the name as a device, whatever its extension.
fn is_device(part: &str) -> bool {
    let stem = part.split('.').next().unwrap_or("").trim_end();
    let numbered = stem.get(..3).is_some_and(|start| {
        start.eq_ignore_ascii_case("com") || start.eq_ignore_ascii_case("lpt")
    }) && {
        // The superscript digits of Latin-1 are numbers of a port too.
        let mut number = stem.chars().skip(3);
        matches!(
            (number.next(), number.next()),
            (Some('0'..='9' | '\u{b9}' | '\u{b2}' | '\u{b3}'), None)
        )
    };
    numbered
        || ["con", "prn", "aux", "nul", "conin$", "conout$"]
            .iter()
            .any(|device| stem.eq_ignore_ascii_case(device))
}

/// A part of a file, read as a file of its own.
struct Window {
    file: File,
    start: u64,
    len: u64,
    at: u64,
    /// How many bytes may still be read.
    allowed: Arc<AtomicU64>,
}

impl Read for Window {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let left = self.len.saturating_sub(self.at);
        let most = usize::try_from(left).map_or(buffer.len(), |left| left.min(buffer.len()));
        let allowed = self.allowed.load(Ordering::Relaxed);
        if allowed == 0 && most > 0 {
            return Err(io::Error::other("too much to read"));
        }
        let most = usize::try_from(allowed).map_or(most, |allowed| allowed.min(most));
        self.file.seek(SeekFrom::Start(self.start + self.at))?;
        let count = self.file.read(&mut buffer[..most])?;
        self.at += count as u64;
        self.allowed
            .store(allowed - count as u64, Ordering::Relaxed);
        Ok(count)
    }
}

impl Seek for Window {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        let to = match to {
            SeekFrom::Start(to) => Some(to),
            SeekFrom::End(by) => self.len.checked_add_signed(by),
            SeekFrom::Current(by) => self.at.checked_add_signed(by),
        };
        self.at = to.ok_or_else(|| io::Error::from(io::ErrorKind::InvalidInput))?;
        Ok(self.at)
    }
}

/// A file of a pak.
#[derive(Debug, Clone, Copy)]
struct Entry {
    index: usize,
    size: u64,
    crc: u32,
}

/// An open pak.
pub struct Pak {
    archive: Mutex<ZipArchive<BufReader<Window>>>,
    files: BTreeMap<String, Entry>,
    /// Every folder that holds a file, at any depth; `""` is the top.
    folders: BTreeSet<String>,
    /// The names of files and folders by their lower case, for systems that do not tell capital
    /// letters apart.
    lower: HashMap<String, String>,
}

impl std::fmt::Debug for Pak {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Pak")
            .field("files", &self.files.len())
            .finish()
    }
}

/// Runs what reads a damaged file, so that a fault of the reader is an error and not the end.
fn guarded<T>(read: impl FnOnce() -> Result<T, PakError>) -> Result<T, PakError> {
    catch_unwind(AssertUnwindSafe(read))
        .unwrap_or_else(|_| Err(PakError::new("the file is damaged")))
}

impl Pak {
    /// Opens a `.ternpak` file and checks what is in it.
    pub fn open(path: &Path) -> Result<Pak, PakError> {
        let metadata = std::fs::metadata(path).map_err(PakError::new)?;
        if !metadata.is_file() {
            return Err(PakError::new("not a file"));
        }
        Pak::open_range(path, 0, metadata.len())
    }

    /// Opens the pak that takes `len` bytes of a file from `start` on.
    pub fn open_range(path: &Path, start: u64, len: u64) -> Result<Pak, PakError> {
        let file = File::open(path).map_err(PakError::new)?;
        let allowed = Arc::new(AtomicU64::new(MAX_LIST));
        let window = Window {
            file,
            start,
            len,
            at: 0,
            allowed: allowed.clone(),
        };
        guarded(|| Pak::check(BufReader::new(window), &allowed))
    }

    fn check(source: BufReader<Window>, allowed: &AtomicU64) -> Result<Pak, PakError> {
        let damaged = |e| PakError::new(format!("not a pak, or a damaged one: {e}"));
        let archive = ZipArchive::new(source);
        if archive.is_err() && allowed.load(Ordering::Relaxed) == 0 {
            return Err(PakError::new("the list of its files is larger than 16 MB"));
        }
        let mut archive = archive.map_err(damaged)?;
        // The files themselves are bounded by the sizes that the list declares.
        allowed.store(u64::MAX, Ordering::Relaxed);
        if archive.len() > MAX_FILES {
            return Err(PakError::new(format!("more than {MAX_FILES} files")));
        }
        let mut files = BTreeMap::new();
        let mut folders = BTreeSet::from([String::new()]);
        let mut lower = HashMap::new();
        let mut total = 0u64;
        let mut names = 0usize;
        for index in 0..archive.len() {
            // This reads the header of the entry, so a file that was cut short shows here.
            let entry = archive.by_index_raw(index).map_err(damaged)?;
            let name = entry
                .name()
                .map_err(|_| PakError::new("a name in it is not text"))?
                .into_owned();
            names = names.saturating_add(name.len());
            if names > MAX_NAMES {
                return Err(PakError::new("the names of its files take more than 2 MB"));
            }
            let is_folder = name.ends_with('/');
            let name = name.strip_suffix('/').unwrap_or(&name).to_string();
            check_name(&name)
                .map_err(|why| PakError::new(format!("the name {name:?} is not safe: {why}")))?;
            let mut above = name.as_str();
            while let Some((folder, _)) = above.rsplit_once('/') {
                folders.insert(folder.to_string());
                above = folder;
            }
            if is_folder {
                folders.insert(name);
                continue;
            }
            if entry.encrypted() {
                return Err(PakError::new(format!("{name} is encrypted")));
            }
            if !matches!(
                entry.compression(),
                CompressionMethod::Stored | CompressionMethod::Deflated
            ) {
                return Err(PakError::new(format!(
                    "{name} is compressed in a way that is not supported"
                )));
            }
            let size = entry.size();
            if size > MAX_FILE {
                return Err(PakError::new(format!("{name} is larger than 256 MB")));
            }
            total = total.saturating_add(size);
            if total > MAX_TOTAL {
                return Err(PakError::new("its files take more than 2 GB"));
            }
            let crc = entry.crc32();
            lower.insert(name.to_lowercase(), name.clone());
            files.insert(name, Entry { index, size, crc });
        }
        if let Some(name) = files.keys().find(|name| folders.contains(*name)) {
            return Err(PakError::new(format!("{name} is a file and a folder")));
        }
        for folder in &folders {
            lower
                .entry(folder.to_lowercase())
                .or_insert_with(|| folder.clone());
        }
        Ok(Pak {
            archive: Mutex::new(archive),
            files,
            folders,
            lower,
        })
    }

    /// The names of its files with their sizes, in order.
    pub fn files(&self) -> impl Iterator<Item = (&str, u64)> {
        self.files
            .iter()
            .map(|(name, entry)| (name.as_str(), entry.size))
    }

    /// The name that the file is kept under. On Windows capital letters do not matter, as for the
    /// files of a folder there.
    pub fn find<'a>(&'a self, name: &str) -> Option<&'a str> {
        if let Some((found, _)) = self.files.get_key_value(name) {
            return Some(found);
        }
        self.otherwise_spelled(name)
            .filter(|found| self.files.contains_key(*found))
    }

    /// The name that differs from `name` only in capital letters, on a system where that is the
    /// same name.
    fn otherwise_spelled(&self, name: &str) -> Option<&str> {
        cfg!(windows)
            .then(|| self.lower.get(&name.to_lowercase()))
            .flatten()
            .map(String::as_str)
    }

    /// Whether there is a file of exactly this name.
    pub fn has_file(&self, name: &str) -> bool {
        self.files.contains_key(name)
    }

    /// The size of a file.
    pub fn size(&self, name: &str) -> Option<u64> {
        self.files.get(self.find(name)?).map(|entry| entry.size)
    }

    /// The checksum of a file.
    pub fn crc(&self, name: &str) -> Option<u32> {
        self.files.get(self.find(name)?).map(|entry| entry.crc)
    }

    /// Whether there is a folder of this name; `""` is the top. Capital letters as for
    /// [`Pak::find`].
    pub fn is_folder(&self, name: &str) -> bool {
        self.folders.contains(name)
            || self
                .otherwise_spelled(name)
                .is_some_and(|found| self.folders.contains(found))
    }

    /// The names of what is right inside a folder.
    pub fn children(&self, folder: &str) -> BTreeSet<&str> {
        let folder = self.otherwise_spelled(folder).unwrap_or(folder);
        let prefix = match folder {
            "" => String::new(),
            _ => format!("{folder}/"),
        };
        let files = self.files.keys().map(String::as_str);
        let folders = self.folders.iter().map(String::as_str);
        files
            .chain(folders)
            .filter_map(|name| name.strip_prefix(&prefix))
            .filter(|rest| !rest.is_empty() && !rest.contains('/'))
            .collect()
    }

    /// The contents of a file, which are checked against its checksum.
    pub fn read(&self, name: &str) -> io::Result<Vec<u8>> {
        let entry = self
            .find(name)
            .and_then(|name| self.files.get(name))
            .copied()
            .ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))?;
        let mut archive = self.archive.lock().unwrap_or_else(PoisonError::into_inner);
        let damaged = |what: &dyn std::fmt::Display| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                format!("{name} is damaged: {what}"),
            )
        };
        guarded(|| {
            let source = archive.by_index(entry.index).map_err(PakError::new)?;
            let mut bytes = Vec::new();
            // Never more than it said it would be, which was checked when the pak was opened.
            source
                .take(entry.size + 1)
                .read_to_end(&mut bytes)
                .map_err(PakError::new)?;
            if bytes.len() as u64 != entry.size {
                return Err(PakError::new("it is not as long as the pak says"));
            }
            Ok(bytes)
        })
        .map_err(|e| damaged(&e))
    }
}

/// Makes a pak. The same files give the same bytes.
pub struct Writer<W: Write + Seek> {
    zip: ZipWriter<W>,
}

/// Endings of files that are compressed already.
const COMPRESSED: &[&str] = &[
    "png", "jpg", "jpeg", "gif", "webp", "ogg", "mp3", "flac", "m4a", "opus", "aac", "mp4", "mkv",
    "webm", "zip",
];

impl<W: Write + Seek> Writer<W> {
    /// A pak written to `out`.
    pub fn new(out: W) -> Self {
        Writer {
            zip: ZipWriter::new(out),
        }
    }

    /// Adds a file, after those whose names come before it.
    pub fn add(&mut self, name: &str, bytes: &[u8]) -> Result<(), PakError> {
        let ending = name.rsplit_once('.').map_or("", |(_, ending)| ending);
        let method = if COMPRESSED.iter().any(|c| ending.eq_ignore_ascii_case(c)) {
            CompressionMethod::Stored
        } else {
            CompressionMethod::Deflated
        };
        let options = SimpleFileOptions::default()
            .compression_method(method)
            .last_modified_time(DateTime::default())
            .unix_permissions(0o644);
        self.zip.start_file(name, options).map_err(PakError::new)?;
        self.zip.write_all(bytes).map_err(PakError::new)
    }

    /// Adds a folder that holds no file. Those of the files need not be added.
    pub fn add_folder(&mut self, name: &str) -> Result<(), PakError> {
        let options = SimpleFileOptions::default()
            .last_modified_time(DateTime::default())
            .unix_permissions(0o755);
        self.zip.add_directory(name, options).map_err(PakError::new)
    }

    /// Writes the list of files that ends the pak.
    pub fn finish(self) -> Result<W, PakError> {
        self.zip.finish().map_err(PakError::new)
    }
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;
    use std::path::PathBuf;

    use super::*;

    fn write(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let mut writer = Writer::new(Cursor::new(Vec::new()));
        for (name, bytes) in entries {
            writer.add(name, bytes).unwrap();
        }
        writer.finish().unwrap().into_inner()
    }

    fn file(name: &str, bytes: &[u8]) -> PathBuf {
        let path = std::env::temp_dir().join(format!("te-pak-{}-{name}", std::process::id()));
        std::fs::write(&path, bytes).unwrap();
        path
    }

    fn open(name: &str, bytes: &[u8]) -> Result<Pak, PakError> {
        let path = file(name, bytes);
        let pak = Pak::open(&path);
        let _ = std::fs::remove_file(&path);
        pak
    }

    #[test]
    fn what_is_written_is_read_back() {
        let text = "x = 1\n".repeat(100);
        let entries: &[(&str, &[u8])] = &[
            ("assets/a.png", b"png"),
            ("levels/one/map.txt", text.as_bytes()),
            ("main.tern", b"print(1)\n"),
        ];
        let bytes = write(entries);
        assert_eq!(bytes, write(entries), "the same files give the same pak");
        let path = file("read", &bytes);
        let pak = Pak::open(&path).unwrap();
        for (name, contents) in entries {
            assert_eq!(pak.read(name).unwrap(), *contents, "{name}");
            assert_eq!(pak.size(name), Some(contents.len() as u64));
        }
        assert!(pak.is_folder("levels") && pak.is_folder("levels/one") && !pak.is_folder("main"));
        assert_eq!(
            pak.children("").into_iter().collect::<Vec<_>>(),
            ["assets", "levels", "main.tern"]
        );
        assert_eq!(pak.children("levels").len(), 1);
        assert_eq!(
            pak.read("no.txt").unwrap_err().kind(),
            io::ErrorKind::NotFound
        );
        assert_eq!(pak.find("MAIN.tern").is_some(), cfg!(windows));
        assert_eq!(pak.is_folder("Levels/ONE"), cfg!(windows));
        assert_eq!(pak.children("LEVELS").len(), usize::from(cfg!(windows)));
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn names_that_would_leave_the_folder_refuse_the_whole_pak() {
        for name in [
            "../escape.txt",
            "a/../../escape.txt",
            "/etc/passwd",
            r"..\escape.txt",
            r"C:\escape.txt",
            "C:escape.txt",
            r"\\host\share\a",
            "a//b",
            "./a",
            "a\nb",
            "nul",
            "sub/CON.txt",
            "com1.png",
            "com\u{b9}",
            "LPT\u{b3}.txt",
            "sub/Com\u{b2}",
            "trailing.",
            "what?",
        ] {
            assert!(check_name(name).is_err(), "{name:?}");
        }
        for name in [
            "a",
            "assets/a b.png",
            "música/ñ.ogg",
            ".hidden",
            "console.txt",
            "com\u{2074}",
            "com\u{b9}0",
        ] {
            assert_eq!(check_name(name), Ok(()), "{name:?}");
        }
        // The writer of the zip library keeps names as they are given.
        for name in ["../escape.txt", "/escape.txt", "C:/escape.txt"] {
            let bytes = write(&[("main.tern", b""), (name, b"gotcha")]);
            let error = open("unsafe", &bytes).unwrap_err().to_string();
            assert!(error.contains("not safe"), "{name}: {error}");
        }
    }

    #[test]
    fn names_that_would_take_much_memory_refuse_the_pak() {
        let deep = "a/".repeat(MAX_DEPTH) + "f";
        assert!(check_name(&deep).is_err());
        assert_eq!(check_name(&deep[2..]), Ok(()));
        let error = open("deep", &write(&[(&deep, b"")]))
            .unwrap_err()
            .to_string();
        assert!(error.contains("folders deep"), "{error}");

        // Many names of the most that one can be: a small file, and every folder of every name
        // would be kept.
        let long = format!("/{}", "a".repeat(30)).repeat(30);
        let names: Vec<String> = (0..MAX_NAMES / long.len() + 1)
            .map(|at| format!("d{at}{long}"))
            .collect();
        let entries: Vec<(&str, &[u8])> = names.iter().map(|n| (n.as_str(), &b""[..])).collect();
        let error = open("names", &write(&entries)).unwrap_err().to_string();
        assert!(error.contains("names of its files"), "{error}");
        assert!(open("some", &write(&entries[..100])).is_ok());
    }

    /// A zip whose list of files gives each of them a comment of `comment` bytes, which the
    /// writer of the library does not do.
    fn with_comments(files: u16, comment: u16) -> Vec<u8> {
        let mut zip = Vec::new();
        let put = |zip: &mut Vec<u8>, fields: &[(u32, usize)]| {
            for &(value, bytes) in fields {
                zip.extend_from_slice(&value.to_le_bytes()[..bytes]);
            }
        };
        // One empty file, which every entry of the list points to.
        put(
            &mut zip,
            &[(0x0403_4b50, 4), (20, 2), (0, 2), (0, 2), (0, 4)],
        );
        put(&mut zip, &[(0, 4), (0, 4), (0, 4), (1, 2), (0, 2)]);
        zip.push(b'f');
        let list = zip.len();
        for at in 0..files {
            let name = format!("{at:05}");
            put(
                &mut zip,
                &[(0x0201_4b50, 4), (20, 2), (20, 2), (0, 2), (0, 2)],
            );
            put(&mut zip, &[(0, 4), (0, 4), (0, 4), (0, 4)]);
            put(
                &mut zip,
                &[(name.len() as u32, 2), (0, 2), (comment.into(), 2)],
            );
            put(&mut zip, &[(0, 2), (0, 2), (0, 4), (0, 4)]);
            zip.extend_from_slice(name.as_bytes());
            zip.resize(zip.len() + usize::from(comment), b'c');
        }
        let size = (zip.len() - list) as u32;
        put(&mut zip, &[(0x0605_4b50, 4), (0, 2), (0, 2)]);
        put(&mut zip, &[(files.into(), 2), (files.into(), 2)]);
        put(&mut zip, &[(size, 4), (list as u32, 4), (0, 2)]);
        zip
    }

    #[test]
    fn a_list_of_files_too_large_to_keep_refuses_the_pak() {
        let small = open("comments", &with_comments(3, 100)).expect("a zip like any other");
        assert_eq!(small.files().count(), 3);
        let error = open("list", &with_comments(300, u16::MAX))
            .unwrap_err()
            .to_string();
        assert!(error.contains("list of its files"), "{error}");

        // The most files and names that a pak can have are far from that.
        let long = "a".repeat(MAX_NAMES / MAX_FILES - 6);
        let names: Vec<String> = (0..MAX_FILES).map(|at| format!("{at:05}-{long}")).collect();
        let entries: Vec<(&str, &[u8])> = names.iter().map(|n| (n.as_str(), &b""[..])).collect();
        let pak = open("most", &write(&entries)).expect("the most that a pak can have");
        assert_eq!(pak.files().count(), MAX_FILES);
    }

    #[test]
    fn a_cut_or_damaged_pak_is_an_error() {
        let noise: Vec<u8> = (0..10_000u32).map(|i| (i * 7919 % 251) as u8).collect();
        let bytes = write(&[("main.tern", b"print(1)\n"), ("data.bin", &noise)]);
        assert!(open("cut0", b"").is_err());
        assert!(open("cut1", b"not a zip at all").is_err());
        for cut in [1, 10, bytes.len() / 2, bytes.len() - 4] {
            assert!(open("cut", &bytes[..bytes.len() - cut]).is_err(), "{cut}");
            assert!(open("tail", &bytes[cut..]).map_or(true, |pak| {
                pak.files().all(|(name, _)| pak.read(name).is_ok())
            }));
        }
        // Every single byte changed: an error or a right answer, never a panic.
        let small = write(&[("main.tern", b"print(1)\n")]);
        for at in 0..small.len() {
            let mut damaged = small.clone();
            damaged[at] ^= 0xff;
            if let Ok(pak) = open("flip", &damaged) {
                let names: Vec<String> = pak.files().map(|(n, _)| n.to_string()).collect();
                for name in names {
                    check_name(&name).unwrap();
                    if let Ok(read) = pak.read(&name) {
                        assert_eq!(read, b"print(1)\n", "byte {at}");
                    }
                }
            }
        }
    }

    /// Changes the unpacked size that the list at the end of the zip declares for its first file.
    fn declare_size(bytes: &mut [u8], size: u32) {
        let at = bytes
            .windows(4)
            .position(|w| w == b"PK\x01\x02")
            .expect("a central directory");
        bytes[at + 24..at + 28].copy_from_slice(&size.to_le_bytes());
    }

    #[test]
    fn a_file_that_unpacks_to_more_than_it_says_is_not_read() {
        let zeros = vec![0u8; 1 << 20];
        let mut bytes = write(&[("zeros", &zeros)]);
        assert!(bytes.len() < 4096);
        declare_size(&mut bytes, 16);
        let pak = open_keeping("bomb", &bytes);
        let error = pak.0.read("zeros").unwrap_err().to_string();
        assert!(error.contains("damaged"), "{error}");
        std::fs::remove_file(pak.1).unwrap();

        let mut bytes = write(&[("zeros", b"small")]);
        declare_size(&mut bytes, 0xf000_0000);
        let error = open("huge", &bytes).unwrap_err().to_string();
        assert!(error.contains("256 MB"), "{error}");
    }

    fn open_keeping(name: &str, bytes: &[u8]) -> (Pak, PathBuf) {
        let path = file(name, bytes);
        (Pak::open(&path).unwrap(), path)
    }
}
