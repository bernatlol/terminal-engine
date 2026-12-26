//! Where Edge, Chrome and Chromium are installed.
//!
//! Only the places their installers use are looked at: never the current folder, and not the `PATH`,
//! which can name folders that others write to. A browser elsewhere is named on the command line.

use std::path::{Path, PathBuf};

/// The places a browser can be installed, the preferred one first.
pub fn candidates() -> Vec<PathBuf> {
    let mut found = Vec::new();
    if cfg!(windows) {
        let roots: Vec<PathBuf> = ["ProgramFiles(x86)", "ProgramFiles", "LOCALAPPDATA"]
            .into_iter()
            .filter_map(std::env::var_os)
            .map(PathBuf::from)
            .filter(|root| is_local(root))
            .collect();
        // Edge comes with Windows, so it is tried before Chrome.
        for program in [
            r"Microsoft\Edge\Application\msedge.exe",
            r"Google\Chrome\Application\chrome.exe",
            r"Chromium\Application\chrome.exe",
        ] {
            found.extend(roots.iter().map(|root| root.join(program)));
        }
    } else if cfg!(target_os = "macos") {
        let programs = [
            "Google Chrome.app/Contents/MacOS/Google Chrome",
            "Microsoft Edge.app/Contents/MacOS/Microsoft Edge",
            "Chromium.app/Contents/MacOS/Chromium",
        ];
        let home = std::env::var_os("HOME")
            .map(|home| PathBuf::from(home).join("Applications"))
            .filter(|folder| folder.is_absolute());
        for folder in [Some(PathBuf::from("/Applications")), home]
            .into_iter()
            .flatten()
        {
            found.extend(programs.iter().map(|program| folder.join(program)));
        }
    } else {
        found.extend(
            [
                "/usr/bin/microsoft-edge",
                "/usr/bin/microsoft-edge-stable",
                "/opt/microsoft/msedge/msedge",
                "/usr/bin/google-chrome",
                "/usr/bin/google-chrome-stable",
                "/opt/google/chrome/chrome",
                "/usr/bin/chromium",
                "/usr/bin/chromium-browser",
                "/snap/bin/chromium",
            ]
            .into_iter()
            .map(PathBuf::from),
        );
    }
    found
}

/// Whether the folder is a full path on a drive of this computer.
fn is_local(folder: &Path) -> bool {
    folder.is_absolute() && !folder.to_string_lossy().starts_with(r"\\")
}

/// The first browser installed, if there is one.
pub fn find() -> Option<PathBuf> {
    candidates().into_iter().find(|path| path.is_file())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_full_paths_are_looked_at() {
        for path in candidates() {
            assert!(path.is_absolute(), "{}", path.display());
        }
        assert!(!is_local(Path::new("somewhere")));
        assert!(!is_local(Path::new("")));
    }
}
