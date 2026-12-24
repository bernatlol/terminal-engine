//! The pure parts of `os.path`: those of CPython's `posixpath` and `ntpath`, which work on text.

/// The rules of paths of a system.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Flavor {
    Posix,
    Nt,
}

impl Flavor {
    /// That of the system Tern runs on, which `os.path` follows as in CPython.
    pub const NATIVE: Flavor = if cfg!(windows) {
        Flavor::Nt
    } else {
        Flavor::Posix
    };

    pub fn separator(self) -> char {
        match self {
            Flavor::Posix => '/',
            Flavor::Nt => '\\',
        }
    }

    fn is_separator(self, c: char) -> bool {
        c == '/' || self == Flavor::Nt && c == '\\'
    }

    /// The drive, the root and the rest of a path.
    pub fn split_root(self, path: &str) -> (&str, &str, &str) {
        let bytes = path.as_bytes();
        let separator = |at: usize| bytes.get(at).is_some_and(|&b| self.is_separator(b as char));
        match self {
            Flavor::Posix => {
                if !separator(0) {
                    ("", "", path)
                } else if !separator(1) || separator(2) {
                    ("", &path[..1], &path[1..])
                } else {
                    // Exactly two slashes may mean something of their own.
                    ("", &path[..2], &path[2..])
                }
            }
            Flavor::Nt => {
                if separator(0) {
                    if !separator(1) {
                        return ("", &path[..1], &path[1..]);
                    }
                    // `\\server\share` or a device.
                    let unc = bytes.len() >= 8
                        && path
                            .get(..8)
                            .is_some_and(|p| p.replace('/', "\\").eq_ignore_ascii_case(r"\\?\UNC\"));
                    let start = if unc { 8 } else { 2 };
                    let next = |from: usize| {
                        path[from..]
                            .find(['/', '\\'])
                            .map(|at| at + from)
                    };
                    match next(start).and_then(|first| next(first + 1)) {
                        Some(end) => (&path[..end], &path[end..end + 1], &path[end + 1..]),
                        None => (path, "", ""),
                    }
                } else if let Some(end) = path
                    .char_indices()
                    .nth(1)
                    .filter(|&(_, c)| c == ':')
                    .map(|(at, _)| at + 1)
                {
                    if separator(end) {
                        (&path[..end], &path[end..end + 1], &path[end + 1..])
                    } else {
                        (&path[..end], "", &path[end..])
                    }
                } else {
                    ("", "", path)
                }
            }
        }
    }

    pub fn join(self, parts: &[&str]) -> String {
        let Some((first, rest)) = parts.split_first() else {
            return String::new();
        };
        match self {
            Flavor::Posix => {
                let mut path = first.to_string();
                for part in rest {
                    if part.starts_with('/') || path.is_empty() {
                        path = part.to_string();
                        continue;
                    }
                    if !path.ends_with('/') {
                        path.push('/');
                    }
                    path.push_str(part);
                }
                path
            }
            Flavor::Nt => {
                let (drive, root, path) = self.split_root(first);
                let (mut drive, mut root, mut path) =
                    (drive.to_string(), root.to_string(), path.to_string());
                for part in rest {
                    let (part_drive, part_root, part_path) = self.split_root(part);
                    if !part_root.is_empty() {
                        if !part_drive.is_empty() || drive.is_empty() {
                            drive = part_drive.to_string();
                        }
                        root = part_root.to_string();
                        path = part_path.to_string();
                        continue;
                    }
                    if !part_drive.is_empty() && part_drive != drive {
                        let other = part_drive.to_lowercase() != drive.to_lowercase();
                        drive = part_drive.to_string();
                        if other {
                            root = String::new();
                            path = part_path.to_string();
                            continue;
                        }
                    }
                    if path.chars().next_back().is_some_and(|c| !self.is_separator(c)) {
                        path.push('\\');
                    }
                    path.push_str(part_path);
                }
                // A share needs a separator before what is in it.
                if !path.is_empty()
                    && root.is_empty()
                    && drive
                        .chars()
                        .next_back()
                        .is_some_and(|c| c != ':' && !self.is_separator(c))
                {
                    return format!("{drive}\\{path}");
                }
                format!("{drive}{root}{path}")
            }
        }
    }

    pub fn split(self, path: &str) -> (String, &str) {
        let (drive, root, rest) = match self {
            Flavor::Posix => ("", "", path),
            Flavor::Nt => self.split_root(path),
        };
        let at = rest
            .rfind(|c| self.is_separator(c))
            .map_or(0, |at| at + 1);
        let (head, tail) = rest.split_at(at);
        let trimmed = head.trim_end_matches(|c| self.is_separator(c));
        match self {
            // A head of slashes only stays as it is.
            Flavor::Posix if trimmed.is_empty() => (head.to_string(), tail),
            _ => (format!("{drive}{root}{trimmed}"), tail),
        }
    }

    /// The path and its extension, with the dot. The dots that start a name are not one.
    pub fn split_extension(self, path: &str) -> (&str, &str) {
        let name = path
            .rfind(|c| self.is_separator(c))
            .map_or(0, |at| at + 1);
        if let Some(dot) = path[name..].rfind('.').map(|at| at + name)
            && path[name..dot].chars().any(|c| c != '.')
        {
            return path.split_at(dot);
        }
        (path, "")
    }

    pub fn split_drive(self, path: &str) -> (&str, &str) {
        match self {
            Flavor::Posix => ("", path),
            Flavor::Nt => {
                let (drive, _, _) = self.split_root(path);
                path.split_at(drive.len())
            }
        }
    }

    pub fn is_absolute(self, path: &str) -> bool {
        match self {
            Flavor::Posix => path.starts_with('/'),
            Flavor::Nt => {
                let start: String = path.chars().take(3).collect::<String>().replace('/', "\\");
                start.starts_with(r"\\") || start.get(1..).is_some_and(|s| s.starts_with(":\\"))
            }
        }
    }

    pub fn normalize(self, path: &str) -> String {
        let path = match self {
            Flavor::Posix => path.to_string(),
            Flavor::Nt => path.replace('/', "\\"),
        };
        let (drive, root, rest) = self.split_root(&path);
        let mut parts: Vec<&str> = Vec::new();
        for part in rest.split(self.separator()) {
            match part {
                "" | "." => {}
                ".." => {
                    if parts.last().is_some_and(|&last| last != "..") {
                        parts.pop();
                    } else if !(parts.is_empty() && !root.is_empty()) {
                        parts.push(part);
                    }
                }
                _ => parts.push(part),
            }
        }
        let joined = format!(
            "{drive}{root}{}",
            parts.join(&self.separator().to_string())
        );
        if joined.is_empty() {
            ".".to_string()
        } else {
            joined
        }
    }

    pub fn normal_case(self, path: &str) -> String {
        match self {
            Flavor::Posix => path.to_string(),
            Flavor::Nt => path.replace('/', "\\").to_lowercase(),
        }
    }

    /// `path` as seen from the folder `start`; both are absolute and normal.
    pub fn relative(self, path: &str, start: &str) -> Result<String, String> {
        let same = |a: &str, b: &str| self.normal_case(a) == self.normal_case(b);
        let (path_drive, _, path_rest) = self.split_root(path);
        let (start_drive, _, start_rest) = self.split_root(start);
        if !same(path_drive, start_drive) {
            return Err(format!(
                "path is on mount '{path_drive}', start on mount '{start_drive}'"
            ));
        }
        let parts = |rest: &str| -> Vec<String> {
            rest.split(self.separator())
                .filter(|p| !p.is_empty())
                .map(str::to_string)
                .collect()
        };
        let (to, from) = (parts(path_rest), parts(start_rest));
        let common = to.iter().zip(&from).take_while(|(a, b)| same(a, b)).count();
        let mut result: Vec<&str> = vec![".."; from.len() - common];
        result.extend(to[common..].iter().map(String::as_str));
        if result.is_empty() {
            return Ok(".".to_string());
        }
        Ok(result.join(&self.separator().to_string()))
    }
}

#[cfg(test)]
mod tests {
    use super::Flavor::{self, Nt, Posix};

    /// Paths and what CPython 3.14 says of them: `normpath`, the two halves of `split`, the
    /// extension of `splitext`, the drive of `splitdrive` and `isabs`, for `posixpath` and then
    /// `ntpath`.
    type Case = (&'static str, [Answers; 2]);
    type Answers = (
        &'static str,
        (&'static str, &'static str),
        &'static str,
        &'static str,
        bool,
    );

    #[rustfmt::skip]
    const CASES: &[Case] = &[
        ("", [(".", ("", ""), "", "", false), (".", ("", ""), "", "", false)]),
        ("a/b/", [("a/b", ("a/b", ""), "", "", false), (r"a\b", ("a/b", ""), "", "", false)]),
        ("/", [("/", ("/", ""), "", "", true), (r"\", ("/", ""), "", "", false)]),
        ("//", [("//", ("//", ""), "", "", true), (r"\\", ("//", ""), "", "//", true)]),
        ("///a", [("/a", ("///", "a"), "", "", true), (r"\\\a", ("///a", ""), "", "///a", true)]),
        ("//a/b", [("//a/b", ("//a", "b"), "", "", true), (r"\\a\b", ("//a/b", ""), "", "//a/b", true)]),
        ("a//b/./c/..", [("a/b", ("a//b/./c", ".."), "", "", false), (r"a\b", ("a//b/./c", ".."), "", "", false)]),
        ("../x/..", [("..", ("../x", ".."), "", "", false), ("..", ("../x", ".."), "", "", false)]),
        ("/..", [("/", ("/", ".."), "", "", true), (r"\", ("/", ".."), "", "", false)]),
        ("dir.d/file", [("dir.d/file", ("dir.d", "file"), "", "", false), (r"dir.d\file", ("dir.d", "file"), "", "", false)]),
        ("a.", [("a.", ("", "a."), ".", "", false), ("a.", ("", "a."), ".", "", false)]),
        ("..rc", [("..rc", ("", "..rc"), "", "", false), ("..rc", ("", "..rc"), "", "", false)]),
        ("archive.tar.gz", [("archive.tar.gz", ("", "archive.tar.gz"), ".gz", "", false), ("archive.tar.gz", ("", "archive.tar.gz"), ".gz", "", false)]),
        (r"C:\a\b", [(r"C:\a\b", ("", r"C:\a\b"), "", "", false), (r"C:\a\b", (r"C:\a", "b"), "", "C:", true)]),
        ("C:a", [("C:a", ("", "C:a"), "", "", false), ("C:a", ("C:", "a"), "", "C:", false)]),
        ("c:/a/../b", [("c:/b", ("c:/a/..", "b"), "", "", false), (r"c:\b", ("c:/a/..", "b"), "", "c:", true)]),
        (r"\\server\share", [(r"\\server\share", ("", r"\\server\share"), "", "", false), (r"\\server\share", (r"\\server\share", ""), "", r"\\server\share", true)]),
        (r"\\server\share\x", [(r"\\server\share\x", ("", r"\\server\share\x"), "", "", false), (r"\\server\share\x", ("\\\\server\\share\\", "x"), "", r"\\server\share", true)]),
        (r"\x", [(r"\x", ("", r"\x"), "", "", false), (r"\x", (r"\", "x"), "", "", false)]),
        ("//server/share/a/..", [("//server/share", ("//server/share/a", ".."), "", "", true), ("\\\\server\\share\\", ("//server/share/a", ".."), "", "//server/share", true)]),
        (r"\\?\C:\a", [(r"\\?\C:\a", ("", r"\\?\C:\a"), "", "", false), (r"\\?\C:\a", ("\\\\?\\C:\\", "a"), "", r"\\?\C:", true)]),
        ("a/.b", [("a/.b", ("a", ".b"), "", "", false), (r"a\.b", ("a", ".b"), "", "", false)]),
    ];

    #[test]
    fn paths_are_those_of_cpython() {
        for &(path, answers) in CASES {
            for (flavor, expected) in [Posix, Nt].into_iter().zip(answers) {
                let (head, tail) = flavor.split(path);
                let got = (
                    flavor.normalize(path),
                    (head, tail),
                    flavor.split_extension(path).1,
                    flavor.split_drive(path).0,
                    flavor.is_absolute(path),
                );
                let (normal, (head, tail), extension, drive, absolute) = expected;
                let expected = (
                    normal.to_string(),
                    (head.to_string(), tail),
                    extension,
                    drive,
                    absolute,
                );
                assert_eq!(got, expected, "{path:?} {flavor:?}");
            }
        }
    }

    #[test]
    fn joining_is_that_of_cpython() {
        let cases: &[(&[&str], &str, &str)] = &[
            (&["a", "b"], "a/b", r"a\b"),
            (&["a", "/b", "c"], "/b/c", r"/b\c"),
            (&["a", ""], "a/", r"a\"),
            (&["", "b"], "b", "b"),
            (&["a/", "b"], "a/b", "a/b"),
            (&["a", "", "b"], "a/b", r"a\b"),
            (&[r"C:\a", "b"], r"C:\a/b", r"C:\a\b"),
            (&[r"C:\a", r"\b"], r"C:\a/\b", r"C:\b"),
            (&[r"C:\a", "D:b"], r"C:\a/D:b", "D:b"),
            (&[r"C:\a", "c:b"], r"C:\a/c:b", r"c:\a\b"),
            (&["C:", "b"], "C:/b", "C:b"),
            (&[r"\\s\h", "b"], r"\\s\h/b", r"\\s\h\b"),
            (&["a", "C:"], "a/C:", "C:"),
            (&[r"a\", "b"], r"a\/b", r"a\b"),
            (&["", ""], "", ""),
            (&["a", "b/"], "a/b/", r"a\b/"),
        ];
        for &(parts, posix, nt) in cases {
            assert_eq!(Posix.join(parts), posix, "{parts:?}");
            assert_eq!(Nt.join(parts), nt, "{parts:?}");
        }
    }

    #[test]
    fn relative_paths_are_those_of_cpython() {
        let check = |flavor: Flavor, path: &str, start: &str, expected: &str| {
            assert_eq!(flavor.relative(path, start).as_deref(), Ok(expected));
        };
        check(Posix, "/c/a/b", "/c/a", "b");
        check(Posix, "/c/a", "/c/a/b", "..");
        check(Posix, "/x/y", "/x/z/w", "../../y");
        check(Nt, r"C:\x\y", r"c:\x\z\w", r"..\..\y");
        check(Nt, r"C:\x", r"C:\x", ".");
    }
}
