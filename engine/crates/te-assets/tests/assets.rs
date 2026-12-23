//! Names, archives, sharing and hot reload.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use te_assets::{Assets, Change, Vfs};
use te_audio::Audio;
use te_gfx::{Framebuffer, Rgba, io};
use zip::write::SimpleFileOptions;

/// A project folder of this test, removed when dropped.
struct Folder(PathBuf);

impl Folder {
    fn new(name: &str) -> Self {
        let path = std::env::temp_dir().join(format!("te-assets-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }

    fn write(&self, name: &str, bytes: impl AsRef<[u8]>) -> PathBuf {
        let path = self.0.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, bytes).unwrap();
        path
    }

    fn assets(&self) -> Assets {
        Assets::new(Vfs::new(&self.0))
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn png(folder: &Folder, color: Rgba) -> Vec<u8> {
    let path = folder.0.join("made.tmp");
    io::save_png(&Framebuffer::filled(4, 3, color), &path).unwrap();
    let bytes = fs::read(&path).unwrap();
    fs::remove_file(path).unwrap();
    bytes
}

/// A mono WAV of `frames` silent samples.
fn wav(frames: u32) -> Vec<u8> {
    let mut out = b"RIFF".to_vec();
    out.extend((36 + frames * 2).to_le_bytes());
    out.extend(b"WAVEfmt \x10\0\0\0\x01\0\x01\0");
    out.extend(8000u32.to_le_bytes());
    out.extend(16000u32.to_le_bytes());
    out.extend(b"\x02\0\x10\0data");
    out.extend((frames * 2).to_le_bytes());
    out.resize(out.len() + frames as usize * 2, 0);
    out
}

fn pak(path: &Path, files: &[(&str, &[u8])]) {
    let mut zip = zip::ZipWriter::new(fs::File::create(path).unwrap());
    for (name, bytes) in files {
        zip.start_file(*name, SimpleFileOptions::default()).unwrap();
        zip.write_all(bytes).unwrap();
    }
    zip.finish().unwrap();
}

/// Calls `poll` until it reports something.
fn changes(assets: &mut Assets) -> Vec<Change> {
    let started = Instant::now();
    loop {
        let changes = assets.poll();
        if !changes.is_empty() {
            return changes;
        }
        assert!(
            started.elapsed() < Duration::from_secs(10),
            "no change was noticed"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// Calls `poll` for a while, expecting nothing.
fn quiet(assets: &mut Assets) {
    let started = Instant::now();
    while started.elapsed() < Duration::from_millis(900) {
        assert_eq!(assets.poll(), []);
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn changed(path: &str) -> Change {
    Change {
        path: path.into(),
        error: None,
    }
}

#[test]
fn files_of_the_project_are_found_by_name() {
    let folder = Folder::new("names");
    folder.write("data/level.txt", "one");
    let vfs = Vfs::new(&folder.0);
    for name in [
        "data/level.txt",
        "data\\level.txt",
        "./data//level.txt",
        "data/x/../level.txt",
    ] {
        assert!(vfs.exists(name), "{name}");
        assert_eq!(vfs.read(name).unwrap(), b"one", "{name}");
    }
    assert!(!vfs.exists("data"));
    assert!(
        vfs.read("data")
            .unwrap_err()
            .to_string()
            .contains("not a file")
    );
    let error = vfs.read("data/none.txt").unwrap_err().to_string();
    assert_eq!(error, "data/none.txt: no such file");
}

#[test]
fn names_cannot_leave_the_project() {
    let folder = Folder::new("escape");
    folder.write("secret.txt", "secret");
    folder.write("game/in.txt", "in");
    let vfs = Vfs::new(folder.0.join("game"));
    let outside = folder.0.join("secret.txt");
    for name in [
        "../secret.txt",
        "a/../../secret.txt",
        "..\\secret.txt",
        "/etc/passwd",
        "\\windows\\win.ini",
        "C:/windows/win.ini",
        "C:secret.txt",
        "res://../../secret.txt",
        "",
        ".",
        "a\0b",
        outside.to_str().unwrap(),
    ] {
        assert!(vfs.read(name).is_err(), "{name:?}");
        assert!(!vfs.exists(name), "{name:?}");
        assert_eq!(vfs.disk_path(name), None, "{name:?}");
        assert!(
            Assets::new(Vfs::new(&folder.0)).watch_file(name).is_err(),
            "{name:?}"
        );
    }
}

#[cfg(unix)]
#[test]
fn a_link_cannot_lead_outside_the_project() {
    use std::os::unix::fs::symlink;

    let folder = Folder::new("links");
    folder.write("secret.txt", "SECRET");
    folder.write("game/inside.txt", "fine");
    let game = folder.0.join("game");
    symlink("../secret.txt", game.join("link.txt")).unwrap();
    symlink("..", game.join("up")).unwrap();
    symlink("inside.txt", game.join("alias.txt")).unwrap();
    // The project itself may be reached through a link.
    symlink("game", folder.0.join("door")).unwrap();

    for root in [game.clone(), folder.0.join("door")] {
        let vfs = Vfs::new(root);
        for name in ["link.txt", "up/secret.txt"] {
            let refused = vfs.read(name).unwrap_err().to_string();
            assert!(refused.contains("outside"), "{refused}");
            assert!(!vfs.exists(name), "{name}");
            assert_eq!(vfs.disk_path(name), None, "{name}");
        }
        for name in ["inside.txt", "alias.txt", "up/game/inside.txt"] {
            assert_eq!(vfs.read(name).unwrap(), b"fine", "{name}");
        }
    }
}

#[test]
fn archives_and_built_in_files_are_read() {
    let folder = Folder::new("paks");
    let first = folder.0.join("first.ternpak");
    pak(
        &first,
        &[
            ("a.txt", b"first a"),
            ("dir/b.txt", b"first b"),
            ("c.txt", b"first c"),
            ("../evil.txt", b"evil"),
            ("/abs.txt", b"evil"),
        ],
    );
    let second = folder.0.join("second.ternpak");
    pak(&second, &[("c.txt", b"second c")]);
    folder.write("game/a.txt", "folder a");

    let mut vfs = Vfs::new(folder.0.join("game"));
    vfs.mount_pak(&first).unwrap();
    vfs.mount_pak(&second).unwrap();
    vfs.add_built_in("hello.txt", &b"hello"[..]).unwrap();
    assert_eq!(vfs.read("a.txt").unwrap(), b"folder a");
    assert_eq!(vfs.read("dir/b.txt").unwrap(), b"first b");
    assert_eq!(vfs.read("dir\\b.txt").unwrap(), b"first b");
    assert_eq!(vfs.read("c.txt").unwrap(), b"second c");
    assert_eq!(vfs.read("res://hello.txt").unwrap(), b"hello");
    assert!(!vfs.exists("hello.txt"));
    assert!(!vfs.exists("evil.txt") && !vfs.exists("abs.txt"));
    assert_eq!(vfs.disk_path("dir/b.txt"), None);
    assert!(vfs.disk_path("a.txt").is_some());

    let mut alone = Vfs::without_folder();
    alone.mount_pak(&first).unwrap();
    assert_eq!(alone.read("a.txt").unwrap(), b"first a");
    let junk = folder.write("junk.ternpak", "not a zip");
    assert!(alone.mount_pak(&junk).is_err());
    assert!(alone.mount_pak(folder.0.join("none.ternpak")).is_err());
    assert!(alone.mount_pak(&folder.0).is_err());
}

#[test]
fn an_asset_is_loaded_once_and_forgotten_with_its_last_handle() {
    let folder = Folder::new("sharing");
    folder.write("hero.png", png(&folder, Rgba::WHITE));
    folder.write("hit.wav", wav(800));
    folder.write("note.txt", "hello");
    let mut assets = folder.assets();
    let hero = assets.image("hero.png").unwrap();
    let again = assets.image("./hero.png").unwrap();
    assert!(Arc::ptr_eq(&hero.get(), &again.get()));
    assert_eq!((hero.get().width(), hero.path()), (4, "hero.png"));
    assert_eq!(assets.sound("hit.wav").unwrap().get().duration(), 0.1);
    let text = assets.text("note.txt").unwrap();
    let raw = assets.bytes("note.txt").unwrap();
    assert_eq!(
        (&*text.get(), &raw.get()[..]),
        (&"hello".to_string(), &b"hello"[..])
    );
    // The sound was dropped at once; the other three are held.
    assert_eq!(assets.loaded(), 3);
    drop((hero, text, raw));
    assert_eq!(assets.loaded(), 1);
    drop(again);
    assert_eq!(assets.loaded(), 0);
}

#[test]
fn what_cannot_be_loaded_gives_an_error_with_its_name() {
    let folder = Folder::new("broken");
    folder.write("broken.png", "not a picture");
    folder.write("broken.wav", "not a sound");
    folder.write("broken.txt", [0xff, 0xfe, 0x00]);
    let mut assets = folder.assets();
    let errors = [
        assets.image("broken.png").unwrap_err(),
        assets.sound("broken.wav").unwrap_err(),
        assets.text("broken.txt").unwrap_err(),
        assets.image("none.png").unwrap_err(),
        assets
            .load_with::<u8>("broken.txt", |_, _| panic!("expected by the test"))
            .unwrap_err(),
    ];
    for error in errors {
        let text = error.to_string();
        assert!(
            text.contains("broken.") || text.contains("none.png"),
            "{text}"
        );
    }
    assert_eq!(assets.loaded(), 0);
}

#[test]
fn a_picture_changed_on_disk_reaches_every_handle() {
    let folder = Folder::new("reload");
    folder.write("art/hero.png", png(&folder, Rgba::rgb(255, 0, 0)));
    let mut assets = folder.assets();
    let hero = assets.image("art/hero.png").unwrap();
    let again = hero.clone();
    assert_eq!(assets.poll(), [], "not watching yet");
    assets.watch();
    quiet(&mut assets);

    folder.write("art/hero.png", png(&folder, Rgba::rgb(0, 0, 255)));
    assert_eq!(changes(&mut assets), [changed("art/hero.png")]);
    assert_eq!(again.get().get(1, 1), Some(Rgba::rgb(0, 0, 255)));
    assert_eq!(hero.version(), 1);
    // Reading it again is not a change.
    quiet(&mut assets);
}

#[test]
fn a_file_replaced_by_renaming_is_noticed() {
    let folder = Folder::new("rename");
    let path = folder.write("note.txt", "old");
    let mut assets = folder.assets();
    assets.watch();
    let note = assets.text("note.txt").unwrap();
    // The way many editors save: a new file takes the place of the old one.
    let new = folder.write("note.txt.new", "new");
    fs::rename(new, &path).unwrap();
    assert_eq!(changes(&mut assets), [changed("note.txt")]);
    assert_eq!(*note.get(), "new");
}

#[test]
fn a_half_written_file_keeps_the_old_contents_until_it_is_whole() {
    let folder = Folder::new("half");
    let red = png(&folder, Rgba::rgb(255, 0, 0));
    let blue = png(&folder, Rgba::rgb(0, 0, 255));
    folder.write("hero.png", &red);
    let mut assets = folder.assets();
    assets.watch();
    let hero = assets.image("hero.png").unwrap();

    folder.write("hero.png", &blue[..blue.len() / 2]);
    let report = changes(&mut assets);
    assert_eq!(report.len(), 1);
    assert!(
        report[0].error.as_ref().unwrap().contains("hero.png"),
        "{report:?}"
    );
    assert_eq!(hero.get().get(0, 0), Some(Rgba::rgb(255, 0, 0)));
    assert_eq!(hero.version(), 0);
    // A file that stays broken is not tried again and again.
    quiet(&mut assets);

    folder.write("hero.png", &blue);
    assert_eq!(changes(&mut assets), [changed("hero.png")]);
    assert_eq!(hero.get().get(0, 0), Some(Rgba::rgb(0, 0, 255)));
}

#[test]
fn a_removed_file_stays_loaded_and_comes_back() {
    let folder = Folder::new("removed");
    let path = folder.write("sub/note.txt", "old");
    let mut assets = folder.assets();
    let note = assets.text("sub/note.txt").unwrap();
    assets.watch();
    fs::remove_file(&path).unwrap();
    fs::remove_dir(folder.0.join("sub")).unwrap();
    quiet(&mut assets);
    assert_eq!(*note.get(), "old");
    // The folder is a new one: the system is no longer watching it, and it is noticed anyway.
    folder.write("sub/note.txt", "back again");
    assert_eq!(changes(&mut assets), [changed("sub/note.txt")]);
    assert_eq!(*note.get(), "back again");
}

#[test]
fn scripts_are_followed_even_before_they_exist() {
    let folder = Folder::new("scripts");
    let mut assets = folder.assets();
    folder.write("main.tern", "print(1)");
    assets.watch_file("main.tern").unwrap();
    assets.watch_file("later.tern").unwrap();
    quiet(&mut assets);
    folder.write("main.tern", "print(22)");
    assert_eq!(changes(&mut assets), [changed("main.tern")]);
    folder.write("later.tern", "print(3)");
    assert_eq!(changes(&mut assets), [changed("later.tern")]);
}

#[test]
fn a_changed_sound_is_heard_the_next_time() {
    let folder = Folder::new("sound");
    folder.write("hit.wav", wav(800));
    let mut assets = folder.assets();
    assets.watch();
    let hit = assets.sound("hit.wav").unwrap();
    let audio = Audio::offline(8000);
    let playing = hit.get().play(&audio);
    folder.write("hit.wav", wav(1600));
    assert_eq!(changes(&mut assets), [changed("hit.wav")]);
    assert_eq!(hit.get().duration(), 0.2);
    assert!(playing.is_playing(), "what was playing goes on");
}

#[test]
fn music_comes_from_the_folder_or_from_an_archive() {
    let folder = Folder::new("music");
    folder.write("game/song.wav", wav(800));
    let packed = folder.0.join("songs.ternpak");
    pak(&packed, &[("packed.wav", &wav(800))]);
    let mut vfs = Vfs::new(folder.0.join("game"));
    vfs.mount_pak(&packed).unwrap();
    let assets = Assets::new(vfs);
    let audio = Audio::offline(8000);
    for name in ["song.wav", "packed.wav"] {
        assets.play_music(&audio, name, true, 0.0).unwrap();
        assert!(audio.music().is_playing(), "{name}");
    }
    assert!(assets.play_music(&audio, "none.wav", true, 0.0).is_err());
    assert!(assets.play_music(&audio, "../song.wav", true, 0.0).is_err());
}
