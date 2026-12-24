//! Running `ffmpeg` and `ffprobe`: never through a shell, never reading the terminal or writing to
//! it, and never left running.
//!
//! A [`Process`] kills its program when it is dropped, which also happens while a panic unwinds.
//! For the ways out that run no destructor (a signal, `std::process::exit`, a closed window), the
//! system is told to end the program with this one: a death signal on Linux, a job object on
//! Windows. Elsewhere the program ends when it next writes to the pipe nobody reads.

use std::ffi::OsString;
use std::io::{self, Read};
use std::path::Path;
use std::process::{Child, ChildStdout, Command, Stdio};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

/// How much of the end of what a program complains about is kept.
const KEPT: usize = 2048;
/// How long a program whose output is over is given to end by itself.
const LEAVING: Duration = Duration::from_secs(2);
/// How long the last of what it wrote is waited for once it has been ended.
const LAST_WORDS: Duration = Duration::from_millis(200);

/// The name `ffmpeg` is given for the file at `path`, which must be absolute: with the `file:`
/// protocol spelled out, nothing in the name is taken as an option or as another protocol.
pub(crate) fn input_name(path: &Path) -> OsString {
    let mut name = OsString::from("file:");
    name.push(path);
    name
}

/// A program that is running, whose output is read through a pipe.
#[derive(Debug)]
pub(crate) struct Process {
    child: Child,
    complaints: Arc<Mutex<Vec<u8>>>,
    listener: Option<JoinHandle<()>>,
    #[cfg(windows)]
    job: Option<job::Job>,
}

impl Process {
    /// Starts `program`. It gets no input, and what it writes to its error output is kept for the
    /// message of a failure.
    ///
    /// On Linux the program ends with the thread that calls this, so it must be one that outlives
    /// the process.
    pub(crate) fn start(program: &Path, args: &[OsString]) -> io::Result<(Self, ChildStdout)> {
        let mut command = Command::new(program);
        command
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        #[cfg(target_os = "linux")]
        {
            use std::os::unix::process::CommandExt;
            // SAFETY: `prctl` is safe to call between fork and exec.
            unsafe {
                command.pre_exec(|| {
                    libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL);
                    Ok(())
                });
            }
        }
        let mut child = command.spawn()?;
        #[cfg(windows)]
        let job = job::Job::holding(&child)
            .inspect_err(|e| tracing::warn!("a child process without a job: {e}"))
            .ok();
        let complaints = Arc::new(Mutex::new(Vec::new()));
        let listener = child.stderr.take().map(|mut errors| {
            let kept = complaints.clone();
            thread::spawn(move || {
                let mut piece = [0u8; 1024];
                while let Ok(n @ 1..) = errors.read(&mut piece) {
                    let mut kept = kept.lock().unwrap_or_else(PoisonError::into_inner);
                    kept.extend_from_slice(&piece[..n]);
                    let extra = kept.len().saturating_sub(KEPT);
                    kept.drain(..extra);
                }
            })
        });
        let output = child
            .stdout
            .take()
            .ok_or_else(|| io::Error::other("no pipe from the program"))?;
        Ok((
            Self {
                child,
                complaints,
                listener,
                #[cfg(windows)]
                job,
            },
            output,
        ))
    }

    /// The number the system gives it.
    pub(crate) fn id(&self) -> u32 {
        self.child.id()
    }

    /// For a program whose output is over: waits for it to leave, and says whether it failed (it
    /// ended with an error, or was ended by something else) and what it complained of last.
    pub(crate) fn finish(&mut self) -> (bool, Option<String>) {
        let since = Instant::now();
        let failed = loop {
            match self.child.try_wait() {
                Ok(Some(status)) => break !status.success(),
                Ok(None) if since.elapsed() < LEAVING => thread::sleep(Duration::from_millis(1)),
                // Still there, or not to be asked: nothing is known against it.
                _ => break false,
            }
        };
        (failed, self.stop())
    }

    /// Ends the program and gives the last line it complained with, if any.
    pub(crate) fn stop(&mut self) -> Option<String> {
        // Both fail when it has ended by itself, which is as good.
        let _ = self.child.kill();
        let _ = self.child.wait();
        // Closing the job ends whatever the program started itself.
        #[cfg(windows)]
        drop(self.job.take());
        // What it wrote last is read at once. Were `ffmpeg` a script that starts the real one, that
        // one could hold the pipe: it is not waited for.
        if let Some(listener) = self.listener.take() {
            let since = Instant::now();
            while !listener.is_finished() && since.elapsed() < LAST_WORDS {
                thread::sleep(Duration::from_millis(1));
            }
            if listener.is_finished() {
                let _ = listener.join();
            }
        }
        let kept = self
            .complaints
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        String::from_utf8_lossy(&kept)
            .lines()
            .map(str::trim)
            .rfind(|line| !line.is_empty())
            .map(crate::printable)
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(windows)]
mod job {
    //! A job object that ends its programs when its last handle closes, which the system does for
    //! a process that ends in any way.

    use std::io;
    use std::os::windows::io::AsRawHandle;
    use std::process::Child;

    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
        JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
        SetInformationJobObject,
    };

    #[derive(Debug)]
    pub(super) struct Job(HANDLE);

    impl Job {
        /// A new job with `child` in it.
        pub(super) fn holding(child: &Child) -> io::Result<Self> {
            // SAFETY: no security attributes and no name.
            let handle = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
            if handle.is_null() {
                return Err(io::Error::last_os_error());
            }
            let job = Job(handle);
            // SAFETY: the structure is plain data, for which zeros mean no limits.
            let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { std::mem::zeroed() };
            limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            // SAFETY: the pointer and the size are those of `limits`, of the class named.
            let set = unsafe {
                SetInformationJobObject(
                    job.0,
                    JobObjectExtendedLimitInformation,
                    std::ptr::from_ref(&limits).cast(),
                    size_of_val(&limits) as u32,
                )
            };
            // SAFETY: both handles are open.
            if set == 0 || unsafe { AssignProcessToJobObject(job.0, child.as_raw_handle()) } == 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(job)
        }
    }

    impl Drop for Job {
        fn drop(&mut self) {
            // SAFETY: the handle is ours and closed once.
            unsafe { CloseHandle(self.0) };
        }
    }
}
