//! Finding `ffmpeg` and `ffprobe`.

use std::env;
use std::path::{Path, PathBuf};

/// Where the two programs are.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tools {
    /// The decoder.
    pub ffmpeg: PathBuf,
    /// The program that says what is in a file.
    pub ffprobe: PathBuf,
}

impl Tools {
    /// Looks for both in the folders of `PATH`.
    ///
    /// Folders given relative to the current one (`.`, or an empty entry) are passed over: a
    /// program called `ffmpeg` that lies next to a video that was downloaded must not be run.
    pub fn find() -> Option<Self> {
        Self::find_in(&env::var_os("PATH")?)
    }

    fn find_in(path: &std::ffi::OsStr) -> Option<Self> {
        let find = |name: &str| {
            let file = format!("{name}{}", env::consts::EXE_SUFFIX);
            env::split_paths(path)
                .filter(|folder| folder.is_absolute())
                .map(|folder| folder.join(&file))
                .find(|file| runnable(file))
        };
        Some(Self {
            ffmpeg: find("ffmpeg")?,
            ffprobe: find("ffprobe")?,
        })
    }
}

#[cfg(unix)]
fn runnable(file: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(file).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}

#[cfg(not(unix))]
fn runnable(file: &Path) -> bool {
    file.is_file()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relative_folders_of_the_path_are_not_searched() {
        let folder = env::temp_dir().join(format!("te-media-tools-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        for name in ["ffmpeg", "ffprobe"] {
            let file = folder.join(format!("{name}{}", env::consts::EXE_SUFFIX));
            std::fs::write(&file, "").unwrap();
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o755)).unwrap();
            }
        }
        let found = Tools::find_in(folder.as_os_str()).expect("an absolute folder");
        assert!(found.ffmpeg.starts_with(&folder));
        let relative = env::join_paths([".", "", "bin"]).unwrap();
        assert_eq!(Tools::find_in(&relative), None);
        std::fs::remove_dir_all(folder).unwrap();
    }
}
