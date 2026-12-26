//! Running git to fetch a package, so that nothing of the repository or of its address makes git
//! run anything (`docs/decisions/026-packages.md`).
//!
//! Git works in a bare repository of its own, in a folder made for one command: there is no
//! working tree, so no checkout, filter or file monitor runs, and files are read one by one as the
//! objects they are. Hooks are turned off, only `https` and `ssh` can be used, nothing is asked at
//! the keyboard, and what is downloaded and how long it takes are bounded.

use std::io::{self, BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, ExitStatus, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use crate::script;

/// What is said when Ctrl+C ends a fetch.
pub const STOPPED: &str = "stopped";
/// Most bytes that a fetch may put on the disk.
pub const MOST_DOWNLOADED: u64 = 128 << 20;
/// Longest that one run of git may take.
const LONGEST: Duration = Duration::from_secs(600);
/// Longest that git may take to read what it already has: a tree made to expand without end.
const LONGEST_LOCAL: Duration = Duration::from_secs(60);
/// Largest single piece of memory that git may take: the whole of a commit, a tree or a file. A
/// commit with an endless message is a few hundred kilobytes to download and hundreds of
/// megabytes to read.
const MOST_ALLOCATED: &str = "128m";
/// How much of what git complains of is kept.
const KEPT_ERRORS: usize = 4096;

/// What `tern add` says when there is no git.
const NO_GIT: &str = "git was not found: `tern add` fetches packages with it. Install it from \
                      https://git-scm.com/downloads and try again";

/// What of a repository to fetch.
pub enum Want<'a> {
    /// What the repository offers when nothing is named.
    Head,
    /// A branch or a tag.
    Named(&'a str),
    /// A commit, by its whole id.
    Commit(&'a str),
}

/// One entry of the tree of a commit.
#[derive(Debug, PartialEq, Eq)]
pub struct Entry {
    /// `100644` or `100755` for a file, `120000` for a link, `040000` for a folder, `160000` for a
    /// submodule.
    pub mode: String,
    /// The id of its object.
    pub id: String,
    /// The bytes of a file, 0 for anything else.
    pub size: u64,
    /// Its path from the top, with `/`, as the bytes that are in the tree.
    pub path: Vec<u8>,
}

/// The git program, looked for in the folders of `PATH` that are not relative to the current one: a
/// `git` that lies in a project that was downloaded is not run.
fn find() -> Option<PathBuf> {
    let file = format!("git{}", std::env::consts::EXE_SUFFIX);
    std::env::split_paths(&std::env::var_os("PATH")?)
        .filter(|folder| folder.is_absolute())
        .map(|folder| folder.join(&file))
        .find(|file| runnable(file))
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

/// Whether the user asked for `tern` to stop: Ctrl+C, or on Unix a signal that would end it.
pub fn stop_asked() -> bool {
    // Ctrl+C is taken either way, so that it does not stop something later.
    script::take_ctrl_c() | (ending::signal().is_some())
}

/// Unix: what ends a program that has not asked for it. Git and ssh are in a group of their own,
/// which the signals of the terminal do not reach: they are to be ended, and the temporary folder
/// removed, before `tern` goes.
pub mod ending {
    #[cfg(unix)]
    use std::sync::atomic::{AtomicI32, Ordering};

    #[cfg(unix)]
    static SIGNAL: AtomicI32 = AtomicI32::new(0);

    #[cfg(unix)]
    extern "C" fn note(signal: libc::c_int) {
        SIGNAL.store(signal, Ordering::SeqCst);
    }

    /// Takes note of SIGTERM, SIGHUP and SIGQUIT, instead of ending at once. One that is ignored,
    /// as `nohup` leaves SIGHUP, stays so.
    pub fn catch() {
        #[cfg(unix)]
        for signal in [libc::SIGTERM, libc::SIGHUP, libc::SIGQUIT] {
            // SAFETY: the structures are zeroed, which is an empty mask and no flags, and then
            // filled in; the handler only stores an atomic, which a handler may.
            unsafe {
                let mut was: libc::sigaction = std::mem::zeroed();
                if libc::sigaction(signal, std::ptr::null(), &mut was) != 0
                    || was.sa_sigaction != libc::SIG_DFL
                {
                    continue;
                }
                let mut action: libc::sigaction = std::mem::zeroed();
                action.sa_sigaction = note as extern "C" fn(libc::c_int) as libc::sighandler_t;
                action.sa_flags = libc::SA_RESTART;
                libc::sigaction(signal, &action, std::ptr::null_mut());
            }
        }
    }

    /// The signal that arrived.
    pub fn signal() -> Option<i32> {
        #[cfg(unix)]
        return Some(SIGNAL.load(Ordering::SeqCst)).filter(|&signal| signal != 0);
        #[cfg(not(unix))]
        None
    }

    /// Ends the program as the signal that arrived would have, so that who started it sees that.
    pub fn as_asked() {
        #[cfg(unix)]
        if let Some(signal) = signal() {
            // SAFETY: the default action is set, and the signal is one that can be raised.
            unsafe {
                libc::signal(signal, libc::SIG_DFL);
                libc::raise(signal);
            }
        }
    }
}

/// A folder of its own for one command, removed when it is done.
struct Work(PathBuf);

impl Work {
    fn new() -> io::Result<Work> {
        let name = format!("tern-add-{}", te_api::project::new_id());
        let folder = std::env::temp_dir().join(name);
        #[cfg_attr(not(unix), allow(unused_mut))]
        let mut builder = std::fs::DirBuilder::new();
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
        // Never one that was there.
        builder.create(&folder)?;
        Ok(Work(folder))
    }
}

impl Drop for Work {
    fn drop(&mut self) {
        // Git makes its objects read-only, which Windows does not remove.
        writable(&self.0);
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn writable(folder: &Path) {
    #[cfg(windows)]
    for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
        let path = entry.path();
        if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
            writable(&path);
        } else if let Ok(about) = entry.metadata() {
            let mut permissions = about.permissions();
            #[allow(clippy::permissions_set_readonly_false)]
            permissions.set_readonly(false);
            let _ = std::fs::set_permissions(&path, permissions);
        }
    }
    #[cfg(not(windows))]
    let _ = folder;
}

/// The bytes of the files under a folder.
fn size_of(folder: &Path) -> u64 {
    std::fs::read_dir(folder)
        .into_iter()
        .flatten()
        .flatten()
        // Asked of the file itself: what the listing says of one that is being written to may be
        // old on NTFS.
        .map(|entry| match std::fs::symlink_metadata(entry.path()) {
            Ok(about) if about.is_dir() => size_of(&entry.path()),
            Ok(about) => about.len(),
            Err(_) => 0,
        })
        .sum()
}

/// A repository of its own to fetch into.
pub struct Git {
    program: PathBuf,
    work: Work,
}

impl Git {
    pub fn new() -> Result<Git, String> {
        let program = find().ok_or(NO_GIT)?;
        let work = Work::new().map_err(|e| format!("cannot make a temporary folder: {e}"))?;
        let git = Git { program, work };
        // For the hooks that are not there, and for a template that brings none.
        std::fs::create_dir(git.nothing())
            .map_err(|e| format!("cannot make a temporary folder: {e}"))?;
        let mut init = git.command();
        init.arg("init").arg("--bare").arg("--quiet");
        let mut template = std::ffi::OsString::from("--template=");
        template.push(git.nothing());
        init.arg(template).arg(git.repository());
        git.run(init, LONGEST_LOCAL, 1 << 16)?;
        Ok(git)
    }

    /// A folder that stays empty.
    fn nothing(&self) -> PathBuf {
        self.work.0.join("nothing")
    }

    fn repository(&self) -> PathBuf {
        self.work.0.join("repository")
    }

    /// Git with what a package could use turned off. What the user set for the network (proxies,
    /// certificates, the keys of ssh, stored passwords) still applies; what is given here with `-c`
    /// is over anything configured.
    fn command(&self) -> Command {
        let mut command = Command::new(&self.program);
        command.current_dir(&self.work.0);
        // A command run from a hook of git has these, which would point it at another repository.
        for name in [
            "GIT_DIR",
            "GIT_WORK_TREE",
            "GIT_COMMON_DIR",
            "GIT_INDEX_FILE",
            "GIT_OBJECT_DIRECTORY",
            "GIT_ALTERNATE_OBJECT_DIRECTORIES",
            "GIT_NAMESPACE",
            "GIT_TEMPLATE_DIR",
        ] {
            command.env_remove(name);
        }
        command
            // Over every `protocol.*.allow`: no `file`, no `ext`, no helper of another transport.
            .env("GIT_ALLOW_PROTOCOL", "https:ssh")
            .env("GIT_PROTOCOL_FROM_USER", "0")
            .env("GIT_NO_REPLACE_OBJECTS", "1")
            .env("GIT_ALLOC_LIMIT", MOST_ALLOCATED)
            // Nothing is asked: not by git, not by ssh, not in a window of a password manager.
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GIT_ASKPASS", "")
            // A program that is not there, in the folder that stays empty.
            .env("SSH_ASKPASS", self.nothing().join("askpass"))
            .env("SSH_ASKPASS_REQUIRE", "force")
            .env("GCM_INTERACTIVE", "never");
        let mut hooks = std::ffi::OsString::from("core.hooksPath=");
        hooks.push(self.nothing());
        command.arg("-c").arg(hooks);
        for setting in [
            "core.fsmonitor=false",
            "core.protectHFS=true",
            "core.protectNTFS=true",
            "credential.interactive=false",
            "transfer.fsckObjects=true",
            "fetch.fsckObjects=true",
            "fetch.recurseSubmodules=false",
            "submodule.recurse=false",
            "gc.auto=0",
            "maintenance.auto=false",
            // Kept as the pack it came in, which only grows as it arrives.
            "fetch.unpackLimit=1",
            "core.bigFileThreshold=16m",
            // Each thread, and each object kept to apply a delta to, may take its own memory.
            "pack.threads=1",
            "core.deltaBaseCacheLimit=32m",
            "http.lowSpeedLimit=1000",
            "http.lowSpeedTime=60",
        ] {
            command.arg("-c").arg(setting);
        }
        command
    }

    fn in_repository(&self) -> Command {
        let mut command = self.command();
        let mut dir = std::ffi::OsString::from("--git-dir=");
        dir.push(self.repository());
        command.arg(dir);
        command
    }

    fn run(&self, command: Command, longest: Duration, most: usize) -> Result<Vec<u8>, String> {
        let bounds = Bounds {
            longest,
            most_output: most,
            folder: &self.work.0,
            most_on_disk: MOST_DOWNLOADED,
        };
        let done = bounded(command, &bounds)?;
        if done.status.success() {
            return Ok(done.output);
        }
        let complaint = String::from_utf8_lossy(&done.errors);
        let complaint = complaint.trim();
        Err(if complaint.contains("over limit") {
            "the repository has a commit, a tree or a file too large to read (more than 128 MB)"
                .to_string()
        } else if complaint.is_empty() {
            format!("git failed ({})", done.status)
        } else {
            format!("git failed:\n{}", crate::packages::clean(complaint))
        })
    }

    fn try_fetch(&self, url: &str, depth: bool, specs: &[&str]) -> Result<(), String> {
        let mut command = self.in_repository();
        command.args(["fetch", "--quiet", "--no-tags", "--no-recurse-submodules"]);
        if depth {
            command.arg("--depth=1");
        }
        // After `--` nothing is an option, whatever it starts with.
        command.arg("--").arg(url).args(specs);
        self.run(command, LONGEST, 1 << 16).map(drop)
    }

    /// The id of the commit that `name` stands for in what was fetched.
    fn commit_of(&self, name: &str) -> Result<String, String> {
        let mut command = self.in_repository();
        command
            .args(["rev-parse", "--verify", "--quiet"])
            .arg(format!("{name}^{{commit}}"));
        let output = self.run(command, LONGEST_LOCAL, 1 << 10)?;
        let id = String::from_utf8_lossy(&output).trim().to_string();
        if crate::packages::is_commit(&id) {
            Ok(id)
        } else {
            Err("that is not a commit".to_string())
        }
    }

    /// Fetches from `url`, which the caller has checked, and gives the id of the commit.
    pub fn fetch(&self, url: &str, want: &Want) -> Result<String, String> {
        match want {
            Want::Head => {
                self.try_fetch(url, true, &["HEAD"])?;
                self.commit_of("FETCH_HEAD")
            }
            Want::Named(name) => {
                self.try_fetch(url, true, &[name])?;
                self.commit_of("FETCH_HEAD")
            }
            Want::Commit(id) => {
                // A server may refuse to give one commit: then all of its history is asked for.
                if self.try_fetch(url, true, &[id]).is_err() {
                    let all = ["+refs/heads/*:refs/heads/*", "+refs/tags/*:refs/tags/*"];
                    self.try_fetch(url, false, &all)?;
                }
                self.commit_of(id)
                    .map_err(|_| format!("there is no commit {id} in that repository"))
            }
        }
    }

    /// The entries of the tree of a commit, folders too; no more than `most`.
    pub fn tree(&self, commit: &str, most: usize) -> Result<Vec<Entry>, String> {
        let mut command = self.in_repository();
        command.args(["ls-tree", "-r", "-t", "-l", "-z", "--full-tree", commit]);
        let too_many = "it has too many files";
        let output = self
            .run(command, LONGEST_LOCAL, most.saturating_mul(1200))
            .map_err(|e| match e.as_str() {
                TOO_MUCH_OUTPUT => too_many.to_string(),
                _ => e,
            })?;
        let entries: Vec<Entry> = output
            .split(|&b| b == 0)
            .filter(|record| !record.is_empty())
            .map(|record| entry(record).ok_or("git listed a tree that cannot be read"))
            .collect::<Result<_, _>>()?;
        if entries.len() > most {
            return Err(too_many.to_string());
        }
        Ok(entries)
    }

    /// A reader of the objects of the repository, as they are: no filter or conversion applies.
    pub fn objects(&self) -> Result<Objects, String> {
        let mut command = self.in_repository();
        command.args(["cat-file", "--batch"]);
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        let mut child = command
            .spawn()
            .map_err(|e| format!("cannot run git: {e}"))?;
        let (Some(ask), Some(answer)) = (child.stdin.take(), child.stdout.take()) else {
            return Err("cannot run git".to_string());
        };
        Ok(Objects {
            child,
            ask: Some(ask),
            answer: BufReader::new(answer),
        })
    }
}

/// `<mode> <type> <id> <size>\t<path>`, of `git ls-tree -l`.
fn entry(record: &[u8]) -> Option<Entry> {
    let tab = record.iter().position(|&b| b == b'\t')?;
    let mut fields = std::str::from_utf8(&record[..tab]).ok()?.split_whitespace();
    let mode = fields.next()?.to_string();
    let _kind = fields.next()?;
    let id = fields.next()?.to_string();
    let size = match fields.next()? {
        "-" => 0,
        size => size.parse().ok()?,
    };
    Some(Entry {
        mode,
        id,
        size,
        path: record[tab + 1..].to_vec(),
    })
}

/// `git cat-file --batch`, asked for one object at a time.
pub struct Objects {
    child: Child,
    ask: Option<ChildStdin>,
    answer: BufReader<ChildStdout>,
}

impl Objects {
    /// The content of a file, whose size the tree gave.
    pub fn read(&mut self, id: &str, size: u64) -> Result<Vec<u8>, String> {
        let damaged = || "git could not give a file of the package".to_string();
        let ask = self.ask.as_mut().ok_or_else(damaged)?;
        writeln!(ask, "{id}")
            .and_then(|()| ask.flush())
            .map_err(|_| damaged())?;
        let mut header = String::new();
        (&mut self.answer)
            .take(200)
            .read_line(&mut header)
            .map_err(|_| damaged())?;
        if header.trim_end() != format!("{id} blob {size}") {
            return Err(damaged());
        }
        let len = usize::try_from(size).map_err(|_| damaged())?;
        // With the line end that follows.
        let mut bytes = vec![0; len.checked_add(1).ok_or_else(damaged)?];
        self.answer.read_exact(&mut bytes).map_err(|_| damaged())?;
        bytes.pop();
        Ok(bytes)
    }
}

impl Drop for Objects {
    fn drop(&mut self) {
        self.ask = None;
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// How far one run of a program may go.
struct Bounds<'a> {
    longest: Duration,
    most_output: usize,
    /// The folder whose files are not to take more than `most_on_disk`.
    folder: &'a Path,
    most_on_disk: u64,
}

struct Done {
    status: ExitStatus,
    output: Vec<u8>,
    errors: Vec<u8>,
}

const TOO_MUCH_OUTPUT: &str = "git said more than it may";

/// Reads a pipe on a thread of its own: at most `most` bytes, and says when there were more.
fn drain(
    pipe: impl Read + Send + 'static,
    most: usize,
    keep_last: bool,
    over: mpsc::Sender<()>,
) -> mpsc::Receiver<Vec<u8>> {
    let (send, receive) = mpsc::channel();
    std::thread::spawn(move || {
        let mut pipe = pipe;
        let mut kept = Vec::new();
        let mut buffer = [0; 1 << 13];
        loop {
            match pipe.read(&mut buffer) {
                Ok(0) | Err(_) => break,
                Ok(count) => kept.extend_from_slice(&buffer[..count]),
            }
            if kept.len() > most {
                if keep_last {
                    kept.drain(..kept.len() - most);
                } else {
                    let _ = over.send(());
                    break;
                }
            }
        }
        let _ = send.send(kept);
    });
    receive
}

/// Runs a program within its bounds, and ends it with every program that it started when it goes
/// past one, or at Ctrl+C.
fn bounded(mut command: Command, bounds: &Bounds) -> Result<Done, String> {
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    // A group of its own, to end all of it at once.
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut command, 0);
    let mut child = command
        .spawn()
        .map_err(|e| format!("cannot run git: {e}"))?;
    let tree = Tree::of(&child);
    let (over, too_much) = mpsc::channel();
    let output = child
        .stdout
        .take()
        .map(|pipe| drain(pipe, bounds.most_output, false, over.clone()));
    let errors = child
        .stderr
        .take()
        .map(|pipe| drain(pipe, KEPT_ERRORS, true, over));
    let start = Instant::now();
    let mut measured = Instant::now();
    let status = loop {
        let stop = |why: &str, child: &mut Child| {
            tree.end(child);
            why.to_string()
        };
        if too_much.try_recv().is_ok() {
            return Err(stop(TOO_MUCH_OUTPUT, &mut child));
        }
        if stop_asked() {
            return Err(stop(STOPPED, &mut child));
        }
        if start.elapsed() > bounds.longest {
            return Err(stop("git took too long, and was stopped", &mut child));
        }
        let ended = child
            .try_wait()
            .map_err(|e| format!("cannot wait for git: {e}"))?;
        // Looked at again when it has ended: it may all have arrived since the last look.
        if ended.is_some() || measured.elapsed() > Duration::from_millis(200) {
            measured = Instant::now();
            if size_of(bounds.folder) > bounds.most_on_disk {
                let why = format!(
                    "the repository is too large: more than {} MB to download",
                    bounds.most_on_disk >> 20
                );
                return Err(stop(&why, &mut child));
            }
        }
        match ended {
            Some(status) => break status,
            None => std::thread::sleep(Duration::from_millis(20)),
        }
    };
    let collect = |pipe: Option<mpsc::Receiver<Vec<u8>>>| {
        // A program that git left behind may hold the pipe open.
        pipe.and_then(|pipe| pipe.recv_timeout(Duration::from_secs(10)).ok())
            .unwrap_or_default()
    };
    let output = collect(output);
    if too_much.try_recv().is_ok() {
        return Err(TOO_MUCH_OUTPUT.to_string());
    }
    Ok(Done {
        status,
        output,
        // Only looked at when it failed: a connection that ssh keeps open holds that pipe.
        errors: if status.success() {
            Vec::new()
        } else {
            collect(errors)
        },
    })
}

/// A program and those that it starts.
struct Tree {
    #[cfg(windows)]
    job: Option<std::os::windows::io::OwnedHandle>,
}

impl Tree {
    #[cfg(windows)]
    fn of(child: &Child) -> Tree {
        use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
        use windows_sys::Win32::System::JobObjects::{AssignProcessToJobObject, CreateJobObjectW};

        // SAFETY: no security attributes and no name.
        let handle = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
        let job = (!handle.is_null()).then(|| {
            // SAFETY: the handle was just made, and is owned by nothing else.
            unsafe { OwnedHandle::from_raw_handle(handle) }
        });
        if let Some(job) = &job {
            // SAFETY: both handles are open.
            unsafe { AssignProcessToJobObject(job.as_raw_handle(), child.as_raw_handle()) };
        }
        Tree { job }
    }

    #[cfg(not(windows))]
    fn of(_child: &Child) -> Tree {
        Tree {}
    }

    fn end(&self, child: &mut Child) {
        #[cfg(windows)]
        if let Some(job) = &self.job {
            use std::os::windows::io::AsRawHandle;
            // SAFETY: the handle is open.
            unsafe {
                windows_sys::Win32::System::JobObjects::TerminateJobObject(job.as_raw_handle(), 1);
            }
        }
        #[cfg(unix)]
        if let Ok(group) = libc::pid_t::try_from(child.id()) {
            // SAFETY: the group is that of the child, which has not been waited for, so that
            // its number is still its own.
            unsafe { libc::kill(-group, libc::SIGKILL) };
        }
        let _ = child.kill();
        let _ = child.wait();
    }
}

#[cfg(test)]
mod tests {
    use std::ffi::OsStr;

    use super::*;

    #[test]
    fn a_line_of_a_tree() {
        let id = "a".repeat(40);
        let line = format!("100644 blob {id}     12\tsome dir/a\tfile");
        assert_eq!(
            entry(line.as_bytes()),
            Some(Entry {
                mode: "100644".into(),
                id: id.clone(),
                size: 12,
                path: b"some dir/a\tfile".to_vec(),
            })
        );
        let folder = format!("040000 tree {id}       -\tart");
        assert_eq!(entry(folder.as_bytes()).map(|e| e.size), Some(0));
        assert_eq!(entry(b"nonsense"), None);
    }

    #[test]
    fn git_is_told_to_run_nothing() {
        let git = Git {
            program: PathBuf::from("git"),
            work: Work::new().expect("a folder"),
        };
        let command = git.command();
        let args: Vec<String> = command
            .get_args()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect();
        for setting in [
            "core.fsmonitor=false",
            "transfer.fsckObjects=true",
            "fetch.recurseSubmodules=false",
        ] {
            assert!(args.iter().any(|a| a == setting), "{setting}: {args:?}");
        }
        assert!(args.iter().any(|a| a.starts_with("core.hooksPath=")));
        let set = |name: &str| {
            command
                .get_envs()
                .find(|(key, _)| *key == OsStr::new(name))
                .and_then(|(_, value)| value)
                .map(|value| value.to_string_lossy().into_owned())
        };
        assert_eq!(set("GIT_ALLOW_PROTOCOL").as_deref(), Some("https:ssh"));
        assert_eq!(set("GIT_TERMINAL_PROMPT").as_deref(), Some("0"));
    }

    /// What is downloaded is counted while git holds it open, where Windows may list it as it was
    /// when it was made.
    #[test]
    fn a_file_still_being_written_is_counted_as_it_is() {
        let work = Work::new().expect("a folder");
        std::fs::create_dir(work.0.join("pack")).expect("a folder");
        let mut file = std::fs::File::create(work.0.join("pack/tmp")).expect("made");
        for written in 1..=3 {
            file.write_all(&[0; 1000]).expect("written");
            assert_eq!(size_of(&work.0), written * 1000);
        }
        drop(file);
    }

    /// As the next test, with the programs of Windows.
    #[cfg(windows)]
    #[test]
    fn what_goes_past_its_bounds_is_ended_with_what_it_started_on_windows() {
        let work = Work::new().expect("a folder");
        let grow = "@echo off\r\n:again\r\necho 0123456789012345678901234567890123456789>>grows\r\n\
                    goto again\r\n";
        std::fs::write(work.0.join("grow.bat"), grow).expect("written");
        // One program that starts another, which does the writing.
        let mut command = Command::new("cmd");
        command.current_dir(&work.0).args(["/C", "cmd /C grow.bat"]);
        let bounds = Bounds {
            longest: Duration::from_secs(600),
            most_output: 1000,
            folder: &work.0,
            most_on_disk: 20_000,
        };
        let error = bounded(command, &bounds).map(drop).expect_err("too large");
        assert!(error.contains("too large"), "{error}");
        let length = || std::fs::metadata(work.0.join("grows")).expect("made").len();
        // The system may still be ending them.
        std::thread::sleep(Duration::from_secs(1));
        let after = length();
        std::thread::sleep(Duration::from_secs(1));
        assert_eq!(length(), after, "the program it started goes on");
    }

    /// A program that goes on writing, with one of its own that does: both end.
    #[cfg(unix)]
    #[test]
    fn what_goes_past_its_bounds_is_ended_with_what_it_started() {
        let work = Work::new().expect("a folder");
        let file = work.0.join("grows");
        let run = |script: &str, longest: u64, most_on_disk: u64| {
            let mut command = Command::new("sh");
            command.current_dir(&work.0).args(["-c", script]);
            let bounds = Bounds {
                longest: Duration::from_secs(longest),
                most_output: 1000,
                folder: &work.0,
                most_on_disk,
            };
            bounded(command, &bounds).map(drop)
        };
        let grow =
            "(while :; do echo 0123456789012345678901234567890123456789 >> grows; done) & wait";
        let error = run(grow, 600, 100_000).expect_err("too large");
        assert!(error.contains("too large"), "{error}");
        let length = || std::fs::metadata(&file).expect("made").len();
        let after = length();
        std::thread::sleep(Duration::from_millis(300));
        assert_eq!(length(), after, "the program it started goes on");

        let error = run("sleep 600", 1, u64::MAX).expect_err("too long");
        assert!(error.contains("too long"), "{error}");
        let error = run("while :; do echo yes; done", 600, u64::MAX).expect_err("too much");
        assert_eq!(error, TOO_MUCH_OUTPUT);
    }
}
