//! `te.media.Video` from a Tern script. The tests that need `ffmpeg` say that they are skipped where
//! it is not installed.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

/// Whether `ffmpeg` is there; if not, a note that the test does nothing here.
fn ffmpeg(test: &str) -> bool {
    let found = Command::new("ffmpeg")
        .arg("-version")
        .output()
        .is_ok_and(|o| o.status.success());
    if !found {
        // Written past the capture of the test runner, so that it is seen.
        let _ = writeln!(std::io::stderr(), "SKIPPED {test}: ffmpeg is not installed");
    }
    found
}

fn scratch(name: &str) -> PathBuf {
    let work = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("video-{name}"));
    let _ = std::fs::remove_dir_all(&work);
    std::fs::create_dir_all(&work).expect("a folder");
    work
}

fn song(work: &Path) {
    let song =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../examples/assets/jukebox/music.ogg");
    std::fs::copy(song, work.join("song.ogg")).expect("a sound");
}

/// Four seconds, 64 x 36, that get lighter by 40 each second.
fn clip(work: &Path) {
    let made = Command::new("ffmpeg")
        .args(["-nostdin", "-v", "error", "-y", "-f", "lavfi", "-i"])
        .arg("color=black:size=64x36:rate=10:duration=4,geq=lum='40+40*floor(T)':cb=128:cr=128")
        .args([
            "-f",
            "lavfi",
            "-i",
            "sine=duration=4",
            "-c:v",
            "mpeg4",
            "-q:v",
            "2",
        ])
        .arg(work.join("clip.mp4"))
        .status()
        .expect("ffmpeg runs");
    assert!(made.success());
}

fn run(work: &Path, script: &str, path: Option<&str>) -> Output {
    std::fs::write(work.join("main.tern"), script).expect("the script");
    let mut command = Command::new(env!("CARGO_BIN_EXE_tern"));
    command
        .args(["run", "--headless", "--size", "64x20", "main.tern"])
        .current_dir(work)
        .env("TERN_DATA_DIR", work.join("data"));
    if let Some(path) = path {
        command.env("PATH", path);
    }
    command.output().expect("tern runs")
}

fn printed(output: &Output) -> String {
    let errors = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success() && errors.is_empty(), "{errors}");
    String::from_utf8_lossy(&output.stdout).replace("\r\n", "\n")
}

#[test]
fn a_video_is_drawn_played_paused_and_moved_about_in() {
    if !ffmpeg("a_video_is_drawn_played_paused_and_moved_about_in") {
        return;
    }
    let work = scratch("play");
    clip(&work);
    // At 30 frames a second: play, pause after 1.5 s, seek while paused, play on.
    let script = r#"
import te
video = te.media.Video("clip.mp4")
print(video.width, video.height, isinstance(video, te.media.Video))

def second():
    # The second of the clip, from how light the picture drawn is.
    return round((te.pget(32, 10).g * 219 / 255 + 16 - 40) / 40)

def update(dt):
    if te.frame == 1:
        video.play()
    if te.frame == 45:
        video.pause()
    if te.frame == 90:
        video.seek(3.2)
    if te.frame == 105:
        video.play()
    if te.frame == 150:
        video.play()
    if te.frame == 170:
        te.quit()

def draw():
    te.cls()
    te.image(video, 0, 0, w=64)
    if te.frame in (10, 40, 80, 95, 120, 140, 160):
        # With only a width the height keeps the shape: 36 rows of the 40 of the screen.
        print(te.frame, second(), te.pget(32, 35).g > 0, te.pget(32, 37).g)

te.run(update, draw, fps=30, mode="half")
"#;
    assert_eq!(
        printed(&run(&work, script, None)),
        "64 36 True\n\
         10 0 True 0\n\
         40 1 True 0\n\
         80 1 True 0\n\
         95 3 True 0\n\
         120 3 True 0\n\
         140 3 True 0\n\
         160 0 True 0\n"
    );
}

#[test]
fn a_video_says_where_it_is_how_long_it_lasts_and_whether_it_ended() {
    if !ffmpeg("a_video_says_where_it_is_how_long_it_lasts_and_whether_it_ended") {
        return;
    }
    let work = scratch("properties");
    clip(&work);
    let script = r#"
import te
video = te.media.Video("clip.mp4")

def say():
    print(video.playing, video.ended, round(video.position, 1), round(video.duration, 1))

say()
try:
    video.position = 2
except AttributeError:
    print("read only")

def draw():
    if te.frame == 1:
        video.play()
    if te.frame == 31:
        say()
    if te.frame == 150:
        say()
        video.play()
        say()
        te.quit()

te.run(None, draw, fps=30)
"#;
    assert_eq!(
        printed(&run(&work, script, None)),
        "False False 0.0 4.0\n\
         read only\n\
         True False 1.0 4.0\n\
         False True 4.0 4.0\n\
         True False 0.0 4.0\n"
    );
}

/// The pictures of videos count against the memory limit, and no more than eight have any.
#[test]
fn many_videos_drawn_large_stay_within_the_memory_limit() {
    if !ffmpeg("many_videos_drawn_large_stay_within_the_memory_limit") {
        return;
    }
    let work = scratch("memory");
    clip(&work);
    let script = r#"
import te
videos = [te.media.Video("clip.mp4") for i in range(60)]

def draw():
    for video in videos:
        video.play()
        te.image(video, 0, 0, w=1920, h=1080)

def update(dt):
    if te.frame == 3:
        te.quit()

te.run(update, draw, fps=30)
print("done")
"#;
    std::fs::write(work.join("main.tern"), script).expect("the script");
    let output = Command::new(env!("CARGO_BIN_EXE_tern"))
        .args([
            "run",
            "--headless",
            "--size",
            "64x20",
            "--memory-limit",
            "128M",
            "main.tern",
        ])
        .current_dir(&work)
        .output()
        .expect("tern runs");
    let errors = String::from_utf8_lossy(&output.stderr);
    assert!(
        !output.status.success() && errors.contains("MemoryError"),
        "{errors}"
    );
}

#[test]
fn a_video_that_cannot_be_played_raises_an_error_of_its_kind() {
    if !ffmpeg("a_video_that_cannot_be_played_raises_an_error_of_its_kind") {
        return;
    }
    let work = scratch("errors");
    std::fs::write(
        work.join("list.ffconcat"),
        "ffconcat version 1.0\nfile x.mp4\n",
    )
    .unwrap();
    let script = r#"
import te
for name in ["gone.mp4", "list.ffconcat", "res://x.mp4", "main.tern"]:
    try:
        te.media.Video(name)
    except FileNotFoundError:
        print("not found", name)
    except ValueError:
        print("cannot play", name)
"#;
    assert_eq!(
        printed(&run(&work, script, None)),
        "not found gone.mp4\ncannot play list.ffconcat\ncannot play res://x.mp4\n\
         cannot play main.tern\n"
    );
}

#[test]
fn without_ffmpeg_sounds_still_play_and_videos_say_what_to_install() {
    let work = scratch("without");
    song(&work);
    std::fs::write(work.join("clip.mp4"), [0u8; 16]).unwrap();
    let script = r#"
import te
try:
    te.media.Video("clip.mp4")
except OSError as error:
    print(error)

song = te.media.Video("song.ogg")
print(song.width, song.height)
song.seek(1)
song.play()

def update(dt):
    if te.frame == 5:
        song.pause()
        song.play()
    if te.frame == 10:
        te.quit()

def draw():
    te.image(song, 0, 0)

te.run(update, draw, fps=30)
print("done")
"#;
    let nothing = work.join("no-programs").display().to_string();
    let printed = printed(&run(&work, script, Some(&nothing)));
    assert!(
        printed.starts_with("te.media.Video: clip.mp4: playing this file needs ffmpeg"),
        "{printed}"
    );
    assert!(printed.contains("winget install ffmpeg"), "{printed}");
    assert!(printed.ends_with("0 0\ndone\n"), "{printed}");
}

/// Looking at a file is the engine's time, not the script's: a slow disk or program does not have
/// the script taken for one that loops.
#[cfg(unix)]
#[test]
fn a_slow_ffprobe_does_not_count_against_the_script() {
    use std::os::unix::fs::PermissionsExt;

    if !ffmpeg("a_slow_ffprobe_does_not_count_against_the_script") {
        return;
    }
    let work = scratch("slow");
    clip(&work);
    let bin = work.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let real = |name: &str| {
        let path = std::env::var_os("PATH").expect("a PATH");
        std::env::split_paths(&path)
            .map(|folder| folder.join(name))
            .find(|file| file.is_file())
            .expect("the program")
    };
    for (name, text) in [
        (
            "ffprobe",
            format!(
                "#!/bin/sh\n/bin/sleep 3\nexec '{}' \"$@\"\n",
                real("ffprobe").display()
            ),
        ),
        (
            "ffmpeg",
            format!("#!/bin/sh\nexec '{}' \"$@\"\n", real("ffmpeg").display()),
        ),
    ] {
        let file = bin.join(name);
        std::fs::write(&file, text).unwrap();
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let script = r#"
import te

video = None

def update(dt):
    global video
    if video is None:
        video = te.media.Video("clip.mp4")
        print(video.width, sum(range(100000)) > 0)
    if te.frame == 3:
        te.quit()

te.run(update, fps=30)
"#;
    let bin = bin.display().to_string();
    assert_eq!(printed(&run(&work, script, Some(&bin))), "64 True\n");
}
