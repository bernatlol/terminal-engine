//! `tern new`: makes a project from one of the templates of `templates/`.

use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

/// Longest name of a project, in characters.
const LONGEST_NAME: usize = 64;

/// What the new project starts from.
#[derive(Clone, Copy, clap::ValueEnum)]
enum Template {
    /// A 2D game: move, collect and keep the best score
    #[value(name = "2d")]
    TwoD,
    /// A 3D scene to walk in
    #[value(name = "3d")]
    ThreeD,
    /// A program with a list and typed text that it saves
    App,
}

impl Template {
    /// The script and the project file.
    fn files(self) -> [(&'static str, &'static str); 2] {
        macro_rules! template {
            ($folder:literal) => {
                [
                    (
                        "main.tern",
                        include_str!(concat!("../templates/", $folder, "/main.tern")),
                    ),
                    (
                        "tern.toml",
                        include_str!(concat!("../templates/", $folder, "/tern.toml")),
                    ),
                ]
            };
        }
        match self {
            Template::TwoD => template!("2d"),
            Template::ThreeD => template!("3d"),
            Template::App => template!("app"),
        }
    }
}

/// Arguments of `tern new`.
#[derive(clap::Args)]
pub struct NewArgs {
    /// The folder to make, which is also the name of the project
    #[arg(value_name = "NAME")]
    folder: PathBuf,
    /// What to start from
    #[arg(long, value_enum, default_value = "2d")]
    template: Template,
}

/// The name of the project that goes in a folder: its last part, when it can name a project.
fn name_of(folder: &Path) -> Result<&str, String> {
    let name = folder
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| format!("'{}' does not name a new folder", folder.display()))?;
    let plain = name
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
    if !plain || name.starts_with('-') || name.len() > LONGEST_NAME {
        return Err(format!(
            "'{name}' cannot name a project: use up to {LONGEST_NAME} letters, digits, - or _, \
             not starting with -"
        ));
    }
    if reserved_by_windows(name) {
        return Err(format!(
            "'{name}' cannot name a project: Windows keeps that name for a device"
        ));
    }
    Ok(name)
}

fn reserved_by_windows(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    let numbered = |prefix| {
        name.strip_prefix(prefix)
            .is_some_and(|n: &str| n.len() == 1 && n.chars().all(|c| c.is_ascii_digit()))
    };
    ["con", "prn", "aux", "nul"].contains(&name.as_str()) || numbered("com") || numbered("lpt")
}

/// Writes the project. Nothing that is already there is written over.
fn create(folder: &Path, name: &str, template: Template) -> Result<(), String> {
    let cannot = |what: &Path, e: io::Error| format!("cannot make {}: {e}", what.display());
    match fs::read_dir(folder) {
        Ok(mut entries) => {
            if entries.next().is_some() {
                return Err(format!("{} is not empty", folder.display()));
            }
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(cannot(folder, e)),
    }
    let assets = folder.join("assets");
    let id = te_api::project::new_id();
    fs::create_dir_all(&assets).map_err(|e| cannot(&assets, e))?;
    let files = template
        .files()
        .into_iter()
        .map(|(file, text)| {
            let text = text.replace("{{name}}", name).replace("{{id}}", &id);
            (folder.join(file), text)
        })
        .chain([
            (assets.join(".gitkeep"), String::new()),
            (
                folder.join(".gitignore"),
                "logs/\nout/\ndist/\n".to_string(),
            ),
        ]);
    for (path, text) in files {
        fs::File::create_new(&path)
            .and_then(|mut file| file.write_all(text.as_bytes()))
            .map_err(|e| cannot(&path, e))?;
    }
    Ok(())
}

/// The folder as it is typed after `tern run`, quoted when a shell would otherwise split or change it.
fn as_argument(folder: &str) -> String {
    // A separator at the end would, on Windows, escape the closing quote.
    let trimmed = folder.trim_end_matches(std::path::is_separator);
    let folder = if trimmed.is_empty() { folder } else { trimmed };
    let plain = |c: char| c.is_alphanumeric() || "-_./:\\".contains(c);
    if folder.chars().all(plain) {
        folder.to_string()
    } else if cfg!(windows) || !folder.contains(['"', '$', '`', '\\', '!']) {
        format!("\"{folder}\"")
    } else {
        format!("'{}'", folder.replace('\'', r"'\''"))
    }
}

/// Makes the project and says how to run it; 2 when it cannot be made.
pub fn run_new(args: &NewArgs) -> ExitCode {
    let made = name_of(&args.folder).and_then(|name| create(&args.folder, name, args.template));
    match made {
        Ok(()) => {
            let folder = args.folder.display();
            let typed = as_argument(&folder.to_string());
            println!("Made {folder}. Run it with: tern run {typed}");
            ExitCode::SUCCESS
        }
        Err(message) => {
            eprintln!("error: {message}");
            ExitCode::from(2)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_command_is_quoted_when_it_has_to_be() {
        assert_eq!(as_argument("games/my_game-2"), "games/my_game-2");
        assert_eq!(as_argument("my games/g1"), "\"my games/g1\"");
        assert_eq!(as_argument("my games/g1/"), "\"my games/g1\"");
        assert_eq!(as_argument("a&b/g1"), "\"a&b/g1\"");
    }

    #[test]
    fn names_of_projects() {
        assert_eq!(name_of(Path::new("games/my_game-2")), Ok("my_game-2"));
        for wrong in [
            "", ".", "..", "a b", "-x", "né", "con", "NUL", "com1", "lpt9", "a\"b",
        ] {
            assert!(name_of(Path::new(wrong)).is_err(), "{wrong:?}");
        }
        assert!(name_of(Path::new(&"a".repeat(65))).is_err());
        assert!(name_of(Path::new("com10")).is_ok());
    }
}
