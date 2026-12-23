//! Loaded assets, shared by name and reloaded when their file changes.

use std::any::{Any, TypeId};
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, PoisonError, RwLock, Weak};

use te_audio::{Audio, Sound};
use te_core::panic::contain;
use te_gfx::Framebuffer;

use crate::vfs::normalise;
use crate::watch::{Stamp, Watcher, stamp};
use crate::{AssetError, Vfs};

/// Turns the contents of a file into an asset. The second argument is the name, for messages.
type Loader<T> = dyn Fn(Vec<u8>, &str) -> Result<T, String> + Send + Sync;

struct Entry<T> {
    name: String,
    value: RwLock<Arc<T>>,
    version: AtomicU64,
    load: Box<Loader<T>>,
    /// The version of the file that was read, when it is one on disk.
    read: RwLock<Stamp>,
}

/// A handle to a loaded asset. All handles of one name share it; when the last one is dropped, the
/// asset is forgotten.
pub struct Asset<T>(Arc<Entry<T>>);

impl<T> Clone for Asset<T> {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}

impl<T> std::fmt::Debug for Asset<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Asset")
            .field("path", &self.0.name)
            .field("version", &self.version())
            .finish()
    }
}

impl<T> Asset<T> {
    /// The contents as they are now. What this returns does not change; ask again after a reload.
    pub fn get(&self) -> Arc<T> {
        self.0
            .value
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// 0 when loaded, and one more after each reload: what was made from the asset is then old.
    pub fn version(&self) -> u64 {
        self.0.version.load(Ordering::Acquire)
    }

    /// The name it was loaded by.
    pub fn path(&self) -> &str {
        &self.0.name
    }
}

/// An entry of any type.
trait Cached: Send + Sync {
    fn reload(&self, vfs: &Vfs, there: Stamp) -> Result<(), AssetError>;
    fn read_stamp(&self) -> Stamp;
}

fn run_loader<T>(load: &Loader<T>, bytes: Vec<u8>, name: &str) -> Result<T, AssetError> {
    // A decoder that panics on a damaged file must not take the program with it.
    contain(|| load(bytes, name))
        .unwrap_or_else(|| Err("this file cannot be decoded".into()))
        .map_err(|e| {
            if e.contains(name) {
                AssetError(e)
            } else {
                AssetError::new(name, e)
            }
        })
}

impl<T: Send + Sync> Cached for Entry<T> {
    fn reload(&self, vfs: &Vfs, there: Stamp) -> Result<(), AssetError> {
        *self.read.write().unwrap_or_else(PoisonError::into_inner) = there;
        let value = run_loader(&*self.load, vfs.read(&self.name)?, &self.name)?;
        *self.value.write().unwrap_or_else(PoisonError::into_inner) = Arc::new(value);
        self.version.fetch_add(1, Ordering::Release);
        Ok(())
    }

    fn read_stamp(&self) -> Stamp {
        *self.read.read().unwrap_or_else(PoisonError::into_inner)
    }
}

/// A file that [`Assets::poll`] found changed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Change {
    /// The name of the file.
    pub path: String,
    /// Why the new contents could not be loaded; the old ones stay. It is tried again when the file
    /// changes again.
    pub error: Option<String>,
}

/// The assets of a program.
pub struct Assets {
    vfs: Vfs,
    /// By the type of the handle and the name. The pointers are weak: the handles own the assets.
    cache: HashMap<(TypeId, String), Slot>,
    watcher: Option<Watcher>,
    /// Files the program asked to be told about.
    followed: HashSet<String>,
}

struct Slot {
    /// The `Weak<Entry<T>>`, to hand out new handles.
    typed: Box<dyn Any + Send>,
    cached: Weak<dyn Cached>,
}

impl std::fmt::Debug for Assets {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Assets")
            .field("vfs", &self.vfs)
            .field("loaded", &self.loaded())
            .field("watching", &self.watcher.is_some())
            .finish()
    }
}

impl Assets {
    /// Assets found through `vfs`. Hot reload is off until [`Assets::watch`].
    pub fn new(vfs: Vfs) -> Self {
        Self {
            vfs,
            cache: HashMap::new(),
            watcher: None,
            followed: HashSet::new(),
        }
    }

    /// The file system they come from.
    pub fn vfs(&self) -> &Vfs {
        &self.vfs
    }

    /// How many assets are loaded and still held by someone.
    pub fn loaded(&self) -> usize {
        self.cache
            .values()
            .filter(|slot| slot.cached.strong_count() > 0)
            .count()
    }

    /// An image: PNG, JPEG, GIF (first frame), BMP or WebP.
    pub fn image(&mut self, path: &str) -> Result<Asset<Framebuffer>, AssetError> {
        self.load_with(path, |bytes, name| {
            te_gfx::io::load_bytes(&bytes, name).map_err(|e| e.to_string())
        })
    }

    /// A sound effect: WAV, OGG Vorbis, MP3 or FLAC.
    pub fn sound(&mut self, path: &str) -> Result<Asset<Sound>, AssetError> {
        self.load_with(path, |bytes, _| {
            Sound::from_bytes(bytes).map_err(|e| e.to_string())
        })
    }

    /// A UTF-8 text file.
    pub fn text(&mut self, path: &str) -> Result<Asset<String>, AssetError> {
        self.load_with(path, |bytes, _| {
            String::from_utf8(bytes).map_err(|_| "not UTF-8 text".into())
        })
    }

    /// Any file, as it is.
    pub fn bytes(&mut self, path: &str) -> Result<Asset<Vec<u8>>, AssetError> {
        self.load_with(path, |bytes, _| Ok(bytes))
    }

    /// An asset of the program's own kind, made by `load` from the contents of the file. Assets are
    /// shared by type and name: a second call with the same two gives the first asset, whatever its
    /// `load`.
    pub fn load_with<T: Send + Sync + 'static>(
        &mut self,
        path: &str,
        load: impl Fn(Vec<u8>, &str) -> Result<T, String> + Send + Sync + 'static,
    ) -> Result<Asset<T>, AssetError> {
        let name = normalise(path)?;
        let key = (TypeId::of::<T>(), name.clone());
        if let Some(entry) = self
            .cache
            .get(&key)
            .and_then(|slot| slot.typed.downcast_ref::<Weak<Entry<T>>>())
            .and_then(Weak::upgrade)
        {
            return Ok(Asset(entry));
        }
        // Before reading: a change in between is then noticed.
        let disk = self.vfs.disk_path(&name);
        let read = disk.as_deref().and_then(stamp);
        let value = run_loader(&load, self.vfs.read(&name)?, &name)?;
        let entry = Arc::new(Entry {
            name: name.clone(),
            value: RwLock::new(Arc::new(value)),
            version: AtomicU64::new(0),
            load: Box::new(load),
            read: RwLock::new(read),
        });
        self.cache.retain(|_, slot| slot.cached.strong_count() > 0);
        let weak = Arc::downgrade(&entry);
        let cached: Weak<dyn Cached> = weak.clone();
        self.cache.insert(
            key,
            Slot {
                typed: Box::new(weak),
                cached,
            },
        );
        if let (Some(watcher), Some(path)) = (self.watcher.as_mut(), disk)
            && !watcher.contains(&name)
        {
            watcher.add(&name, path, read);
        }
        Ok(Asset(entry))
    }

    /// Plays a file as music (see [`te_audio::Music::play`]), from the project folder, an archive or
    /// the built-in files.
    pub fn play_music(
        &self,
        audio: &Audio,
        path: &str,
        looping: bool,
        fade: f32,
    ) -> Result<(), AssetError> {
        let name = normalise(path)?;
        match self.vfs.disk_path(&name) {
            Some(disk) => audio.music().play(disk, looping, fade),
            None => audio
                .music()
                .play_bytes(self.vfs.read(&name)?.into(), looping, fade),
        }
        .map_err(|e| AssetError(e.to_string()))
    }

    /// Turns on hot reload, for what is loaded already and what is loaded later. Call
    /// [`Assets::poll`] once per frame from then on.
    pub fn watch(&mut self) {
        if self.watcher.is_some() {
            return;
        }
        let mut watcher = Watcher::new();
        for ((_, name), slot) in &self.cache {
            if let Some(entry) = slot.cached.upgrade()
                && let Some(path) = self.vfs.disk_path(name)
            {
                watcher.add(name, path, entry.read_stamp());
            }
        }
        for name in &self.followed {
            if let Some(path) = self.vfs.would_be_at(name) {
                let seen = stamp(&path);
                watcher.add(name, path, seen);
            }
        }
        self.watcher = Some(watcher);
    }

    /// Asks to be told by [`Assets::poll`] when a file of the project folder changes, loaded as an
    /// asset or not: a script, for instance. The file need not exist yet. It also turns on hot reload.
    pub fn watch_file(&mut self, path: &str) -> Result<(), AssetError> {
        let name = normalise(path)?;
        let Some(disk) = self.vfs.would_be_at(&name) else {
            return Err(AssetError::new(&name, "not a file of the project folder"));
        };
        self.followed.insert(name.clone());
        match self.watcher.as_mut() {
            Some(watcher) => {
                if !watcher.contains(&name) {
                    let seen = stamp(&disk);
                    watcher.add(&name, disk, seen);
                }
            }
            None => self.watch(),
        }
        Ok(())
    }

    /// Loads again what changed on disk and says what did. It never waits; without [`Assets::watch`]
    /// it gives nothing.
    pub fn poll(&mut self) -> Vec<Change> {
        let Some(watcher) = self.watcher.as_mut() else {
            return Vec::new();
        };
        let held: HashSet<&str> = self
            .cache
            .iter()
            .filter(|(_, slot)| slot.cached.strong_count() > 0)
            .map(|((_, name), _)| name.as_str())
            .collect();
        watcher.retain(|name| held.contains(name) || self.followed.contains(name));
        let mut changes = Vec::new();
        for (name, there) in watcher.changed() {
            let mut error = None;
            for ((_, cached_name), slot) in &self.cache {
                if *cached_name == name
                    && let Some(entry) = slot.cached.upgrade()
                    && let Err(e) = entry.reload(&self.vfs, there)
                {
                    tracing::warn!("keeping the old version of {name}: {e}");
                    error = Some(e.to_string());
                }
            }
            changes.push(Change { path: name, error });
        }
        changes
    }
}
