//! Unix: the browser reads the protocol from descriptor 3 and writes it to descriptor 4. It runs in a
//! process group of its own, so that all its processes can be killed together and the keys of the
//! terminal do not reach them.

use std::collections::VecDeque;
use std::fs::File;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex, Once};
use std::thread;

/// Lines of what the browser writes about itself that are kept, to say why it did not start.
const KEPT: usize = 20;
/// The longest path of a profile whose folder can also be the browser's temporary one: it makes a
/// socket some 45 bytes further down, and the path of a socket has little over 100.
const SHORT: usize = 58;

pub(super) struct Child {
    child: std::process::Child,
    complaints: Arc<Mutex<VecDeque<String>>>,
}

type Ends = (Child, Box<dyn Read + Send>, Box<dyn Write + Send>);

/// A pipe whose ends are closed in any program started.
fn pipe() -> io::Result<(OwnedFd, OwnedFd)> {
    let mut ends = [0; 2];
    #[cfg(any(target_os = "linux", target_os = "android"))]
    // SAFETY: room for the two descriptors.
    let failed = unsafe { libc::pipe2(ends.as_mut_ptr(), libc::O_CLOEXEC) } != 0;
    #[cfg(not(any(target_os = "linux", target_os = "android")))]
    // SAFETY: the same; the descriptors are marked right after.
    let failed = unsafe {
        libc::pipe(ends.as_mut_ptr()) != 0
            || libc::fcntl(ends[0], libc::F_SETFD, libc::FD_CLOEXEC) != 0
            || libc::fcntl(ends[1], libc::F_SETFD, libc::FD_CLOEXEC) != 0
    };
    if failed {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: two new descriptors that nothing else owns.
    Ok(unsafe { (OwnedFd::from_raw_fd(ends[0]), OwnedFd::from_raw_fd(ends[1])) })
}

/// A copy of `fd` numbered 10 or more, out of the way of 3 and 4.
fn high(fd: &OwnedFd) -> io::Result<OwnedFd> {
    // SAFETY: no pointers.
    let copy = unsafe { libc::fcntl(fd.as_raw_fd(), libc::F_DUPFD_CLOEXEC, 10) };
    if copy < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: a new descriptor that nothing else owns.
    Ok(unsafe { OwnedFd::from_raw_fd(copy) })
}

pub(super) fn start(program: &Path, switches: &[String], profile: &Path) -> io::Result<Ends> {
    // The first ends stay open until the program has started: they keep 3 and 4 taken, so that nothing
    // the standard library opens meanwhile lands there, to be overwritten in the new process.
    let (commands_out, commands_in) = pipe()?;
    let (answers_out, answers_in) = pipe()?;
    let browser_reads = high(&commands_out)?;
    let browser_writes = high(&answers_in)?;
    let (from, to) = (browser_reads.as_raw_fd(), browser_writes.as_raw_fd());

    let mut command = Command::new(program);
    command
        .args(switches)
        .current_dir(profile)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .process_group(0)
        .envs(crate::profile::variables(profile));
    // What the browser leaves in the temporary folder when it is killed then goes with the profile.
    if profile.as_os_str().len() <= SHORT {
        command.env("TMPDIR", profile);
    }
    // SAFETY: only async-signal-safe calls between `fork` and `exec`.
    unsafe {
        command.pre_exec(move || {
            // The copies keep none of the close-on-exec marks.
            if libc::dup2(from, 3) < 0 || libc::dup2(to, 4) < 0 {
                return Err(io::Error::last_os_error());
            }
            // The browser does not outlive the program, even if that is killed outright.
            #[cfg(target_os = "linux")]
            libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL);
            Ok(())
        });
    }
    let mut child = command.spawn()?;
    drop((commands_out, answers_in, browser_reads, browser_writes));

    let complaints = Arc::new(Mutex::new(VecDeque::new()));
    if let Some(errors) = child.stderr.take() {
        let kept = complaints.clone();
        thread::Builder::new()
            .name("tern-browser-errors".into())
            .spawn(move || keep_last(errors, &kept))?;
    }
    Ok((
        Child { child, complaints },
        Box::new(File::from(answers_out)),
        Box::new(File::from(commands_in)),
    ))
}

/// Reads what the browser says until it ends, keeping the last lines.
fn keep_last(errors: impl Read, kept: &Mutex<VecDeque<String>>) {
    let mut errors = BufReader::new(errors);
    let mut line = Vec::new();
    loop {
        line.clear();
        // Never more than a few KB of one line.
        match Read::take(&mut errors, 4096).read_until(b'\n', &mut line) {
            Ok(0) | Err(_) => return,
            Ok(_) => {}
        }
        keep(
            &mut super::lock(kept),
            String::from_utf8_lossy(&line).trim_end().to_string(),
        );
    }
}

/// Adds a line, dropping the oldest one. The line that says why the browser gave up is followed by a
/// long trace, so it is not the one dropped.
fn keep(kept: &mut VecDeque<String>, line: String) {
    if kept.len() == KEPT {
        let oldest = kept.iter().position(|l| !l.contains("FATAL")).unwrap_or(0);
        kept.remove(oldest);
    }
    kept.push_back(line);
}

impl Child {
    pub(super) fn id(&self) -> u32 {
        self.child.id()
    }

    pub(super) fn has_exited(&mut self) -> bool {
        !matches!(self.child.try_wait(), Ok(None))
    }

    /// Kills the browser and every process of its group.
    pub(super) fn kill(&mut self) {
        if let Ok(group) = i32::try_from(self.child.id())
            && group > 1
        {
            // SAFETY: no pointers. A group with nobody left gives an error.
            unsafe { libc::kill(-group, libc::SIGKILL) };
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }

    pub(super) fn complaints(&self) -> String {
        super::lock(&self.complaints)
            .iter()
            .cloned()
            .collect::<Vec<_>>()
            .join("\n")
    }
}

/// Calls `end_all` when the program leaves through `std::process::exit`.
pub(super) fn on_exit(end_all: fn()) {
    static ONCE: Once = Once::new();
    static END: std::sync::OnceLock<fn()> = std::sync::OnceLock::new();
    extern "C" fn at_exit() {
        if let Some(end) = END.get() {
            end();
        }
    }
    ONCE.call_once(|| {
        let _ = END.set(end_all);
        // SAFETY: `at_exit` has the signature C expects and lives as long as the program.
        unsafe { libc::atexit(at_exit) };
    });
}

/// Whether there is a process with this number.
pub(crate) fn alive(process: u32) -> bool {
    let Ok(process) = i32::try_from(process) else {
        return false;
    };
    // SAFETY: signal 0 only asks.
    let answer = unsafe { libc::kill(process, 0) };
    answer == 0 || io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn why_the_browser_gave_up_is_kept_however_long_it_goes_on() {
        let mut kept = VecDeque::new();
        keep(&mut kept, "FATAL: why".into());
        for i in 0..100 {
            keep(&mut kept, format!("#{i} in the trace"));
        }
        assert_eq!(kept.len(), KEPT);
        assert_eq!(kept[0], "FATAL: why");
        assert_eq!(kept[KEPT - 1], "#99 in the trace");
    }
}
