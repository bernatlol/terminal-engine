//! Windows: the browser gets the two ends of its pipes as inherited handles, and nothing else. It is
//! told their numbers on its command line, and finds them as descriptors 3 and 4 of the C runtime too,
//! which is where older versions look. All its processes are in a job that is closed with this program,
//! however it ends.

use std::ffi::{OsStr, OsString, c_void};
use std::fs::File;
use std::io::{self, Read, Write};
use std::iter::once;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::Path;
use std::sync::{Once, OnceLock};

use windows_sys::Win32::Foundation::{
    HANDLE, HANDLE_FLAG_INHERIT, INVALID_HANDLE_VALUE, STILL_ACTIVE, SetHandleInformation,
    WAIT_OBJECT_0,
};
use windows_sys::Win32::Security::SECURITY_ATTRIBUTES;
use windows_sys::Win32::Storage::FileSystem::{
    CreateFileW, FILE_GENERIC_READ, FILE_GENERIC_WRITE, FILE_SHARE_READ, FILE_SHARE_WRITE,
    OPEN_EXISTING,
};
use windows_sys::Win32::System::Console::SetConsoleCtrlHandler;
use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
    SetInformationJobObject, TerminateJobObject,
};
use windows_sys::Win32::System::Pipes::CreatePipe;
use windows_sys::Win32::System::Threading::{
    CREATE_NEW_PROCESS_GROUP, CREATE_SUSPENDED, CREATE_UNICODE_ENVIRONMENT, CreateProcessW,
    DeleteProcThreadAttributeList, EXTENDED_STARTUPINFO_PRESENT, GetExitCodeProcess,
    InitializeProcThreadAttributeList, OpenProcess, PROC_THREAD_ATTRIBUTE_HANDLE_LIST,
    PROCESS_INFORMATION, PROCESS_QUERY_LIMITED_INFORMATION, ResumeThread, STARTF_USESTDHANDLES,
    STARTUPINFOEXW, TerminateProcess, UpdateProcThreadAttribute, WaitForSingleObject,
};

// Marks of a descriptor the C runtime of a new process takes over.
const FOPEN: u8 = 0x01;
const FPIPE: u8 = 0x08;
const FDEV: u8 = 0x40;

pub(super) struct Child {
    process: OwnedHandle,
    job: OwnedHandle,
    id: u32,
}

type Ends = (Child, Box<dyn Read + Send>, Box<dyn Write + Send>);

fn wide(text: &OsStr) -> Vec<u16> {
    text.encode_wide().chain(once(0)).collect()
}

/// The handle `raw` that a Windows call returned, or why it failed.
fn owned(raw: HANDLE) -> io::Result<OwnedHandle> {
    if raw.is_null() || raw == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: a new handle that nothing else owns.
    Ok(unsafe { OwnedHandle::from_raw_handle(raw.cast()) })
}

fn check(ok: i32) -> io::Result<()> {
    if ok == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

fn raw(handle: &OwnedHandle) -> HANDLE {
    handle.as_raw_handle().cast()
}

fn inherit(handle: &OwnedHandle, yes: bool) -> io::Result<()> {
    let flags = if yes { HANDLE_FLAG_INHERIT } else { 0 };
    // SAFETY: a valid handle.
    check(unsafe { SetHandleInformation(raw(handle), HANDLE_FLAG_INHERIT, flags) })
}

/// A pipe: the end to read from and the end to write to. Neither is inherited yet.
fn pipe() -> io::Result<(OwnedHandle, OwnedHandle)> {
    let (mut read, mut write) = (std::ptr::null_mut(), std::ptr::null_mut());
    // SAFETY: two valid places for the results.
    check(unsafe { CreatePipe(&mut read, &mut write, std::ptr::null(), 0) })?;
    Ok((owned(read)?, owned(write)?))
}

/// The device that takes everything and gives nothing.
fn nul() -> io::Result<OwnedHandle> {
    let name = wide(OsStr::new("NUL"));
    let attributes = SECURITY_ATTRIBUTES {
        nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: std::ptr::null_mut(),
        bInheritHandle: 1,
    };
    // SAFETY: a NUL terminated name and valid attributes.
    owned(unsafe {
        CreateFileW(
            name.as_ptr(),
            FILE_GENERIC_READ | FILE_GENERIC_WRITE,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            &attributes,
            OPEN_EXISTING,
            0,
            std::ptr::null_mut(),
        )
    })
}

/// Adds `argument` to a command line, quoted so that the C runtime reads it back as it is.
fn quote(line: &mut Vec<u16>, argument: &OsStr) {
    if !line.is_empty() {
        line.push(u16::from(b' '));
    }
    line.push(u16::from(b'"'));
    let mut slashes = 0;
    for unit in argument.encode_wide() {
        if unit == u16::from(b'\\') {
            slashes += 1;
        } else {
            if unit == u16::from(b'"') {
                // The backslashes before a quote are doubled, and one more goes before it.
                line.extend(std::iter::repeat_n(u16::from(b'\\'), slashes + 1));
            }
            slashes = 0;
        }
        line.push(unit);
    }
    // And those before the closing quote.
    line.extend(std::iter::repeat_n(u16::from(b'\\'), slashes));
    line.push(u16::from(b'"'));
}

/// The block by which the C runtime hands descriptors to a new process: how many, a mark for each and
/// the handle of each.
fn descriptors(handles: &[(u8, HANDLE)]) -> Vec<u8> {
    let mut block = (handles.len() as u32).to_le_bytes().to_vec();
    block.extend(handles.iter().map(|(mark, _)| mark));
    for (_, handle) in handles {
        block.extend((*handle as usize).to_le_bytes());
    }
    block
}

/// The environment of a new process: `ours`, with these variables set, as Windows wants it.
fn environment(
    ours: impl Iterator<Item = (OsString, OsString)>,
    set: &[(&str, std::path::PathBuf)],
) -> Vec<u16> {
    // Names are the same however they are capitalised.
    let upper = |name: &OsStr| name.to_string_lossy().to_uppercase();
    let mut all: Vec<(String, OsString, OsString)> = ours
        .filter(|(name, _)| {
            !set.iter()
                .any(|(new, _)| upper(name) == upper(new.as_ref()))
        })
        .chain(set.iter().map(|(name, value)| (name.into(), value.into())))
        .map(|(name, value)| (upper(&name), name, value))
        .collect();
    all.sort();
    let mut block = Vec::new();
    for (_, name, value) in all {
        block.extend(name.encode_wide());
        block.push(u16::from(b'='));
        block.extend(value.encode_wide());
        block.push(0);
    }
    block.push(0);
    block
}

/// The list of the handles a new process inherits, in the memory Windows wants for it.
struct Attributes {
    memory: Vec<usize>,
}

impl Attributes {
    fn inheriting(handles: &[HANDLE]) -> io::Result<Self> {
        let mut size = 0;
        // SAFETY: asks for the size; it always says it failed.
        unsafe { InitializeProcThreadAttributeList(std::ptr::null_mut(), 1, 0, &mut size) };
        let mut memory = vec![0usize; size.div_ceil(size_of::<usize>()).max(1)];
        let list = memory.as_mut_ptr().cast::<c_void>();
        // SAFETY: memory of the size asked for.
        check(unsafe { InitializeProcThreadAttributeList(list, 1, 0, &mut size) })?;
        let mut attributes = Self { memory };
        // SAFETY: `handles` outlives the call that starts the process.
        check(unsafe {
            UpdateProcThreadAttribute(
                attributes.list(),
                0,
                PROC_THREAD_ATTRIBUTE_HANDLE_LIST as usize,
                handles.as_ptr().cast(),
                size_of_val(handles),
                std::ptr::null_mut(),
                std::ptr::null(),
            )
        })?;
        Ok(attributes)
    }

    fn list(&mut self) -> *mut c_void {
        self.memory.as_mut_ptr().cast()
    }
}

impl Drop for Attributes {
    fn drop(&mut self) {
        // SAFETY: initialised in `inheriting`.
        unsafe { DeleteProcThreadAttributeList(self.list()) };
    }
}

/// A job whose processes end when its last handle closes, as it does when this program ends.
fn job() -> io::Result<OwnedHandle> {
    // SAFETY: no name and no attributes.
    let job = owned(unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) })?;
    // SAFETY: plain data, and all zeros is no limit.
    let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { std::mem::zeroed() };
    limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
    // SAFETY: the structure the class asks for, with its size.
    check(unsafe {
        SetInformationJobObject(
            raw(&job),
            JobObjectExtendedLimitInformation,
            (&raw const limits).cast(),
            size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
        )
    })?;
    Ok(job)
}

pub(super) fn start(program: &Path, switches: &[String], profile: &Path) -> io::Result<Ends> {
    // Windows would run a batch file through `cmd`, which reads a command line by other rules.
    if !program
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("exe"))
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "the browser has to be a .exe program",
        ));
    }
    let (browser_reads, commands) = pipe()?;
    let (answers, browser_writes) = pipe()?;
    inherit(&browser_reads, true)?;
    inherit(&browser_writes, true)?;
    let nul = nul()?;

    let mut line = Vec::new();
    quote(&mut line, program.as_os_str());
    for switch in switches {
        quote(&mut line, OsStr::new(switch));
    }
    let pipes = format!(
        "--remote-debugging-io-pipes={},{}",
        raw(&browser_reads) as usize,
        raw(&browser_writes) as usize
    );
    quote(&mut line, OsStr::new(&pipes));
    line.push(0);

    let standard = (FOPEN | FDEV, raw(&nul));
    let mut block = descriptors(&[
        standard,
        standard,
        standard,
        (FOPEN | FPIPE, raw(&browser_reads)),
        (FOPEN | FPIPE, raw(&browser_writes)),
    ]);
    let inherited = [raw(&nul), raw(&browser_reads), raw(&browser_writes)];
    let mut attributes = Attributes::inheriting(&inherited)?;

    // SAFETY: plain data, and all zeros means "as usual".
    let mut startup: STARTUPINFOEXW = unsafe { std::mem::zeroed() };
    startup.StartupInfo.cb = size_of::<STARTUPINFOEXW>() as u32;
    startup.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
    startup.StartupInfo.hStdInput = raw(&nul);
    startup.StartupInfo.hStdOutput = raw(&nul);
    startup.StartupInfo.hStdError = raw(&nul);
    startup.StartupInfo.cbReserved2 = block.len() as u16;
    startup.StartupInfo.lpReserved2 = block.as_mut_ptr();
    startup.lpAttributeList = attributes.list();

    let job = job()?;
    let program = wide(program.as_os_str());
    let folder = wide(profile.as_os_str());
    let variables = environment(std::env::vars_os(), &crate::profile::variables(profile));
    // SAFETY: plain data, filled by the call.
    let mut info: PROCESS_INFORMATION = unsafe { std::mem::zeroed() };
    // Suspended, so that it is in the job before it can start anything.
    let flags = CREATE_SUSPENDED
        | CREATE_NEW_PROCESS_GROUP
        | CREATE_UNICODE_ENVIRONMENT
        | EXTENDED_STARTUPINFO_PRESENT;
    // SAFETY: NUL terminated strings, a command line that may be written to, and structures that live
    // through the call.
    check(unsafe {
        CreateProcessW(
            program.as_ptr(),
            line.as_mut_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            1,
            flags,
            variables.as_ptr().cast(),
            folder.as_ptr(),
            &startup.StartupInfo,
            &mut info,
        )
    })?;
    let process = owned(info.hProcess)?;
    let thread = owned(info.hThread)?;
    // SAFETY: two valid handles.
    if let Err(e) = check(unsafe { AssignProcessToJobObject(raw(&job), raw(&process)) }) {
        // SAFETY: a valid handle.
        unsafe { TerminateProcess(raw(&process), 1) };
        return Err(e);
    }
    // SAFETY: a valid handle.
    unsafe { ResumeThread(raw(&thread)) };
    Ok((
        Child {
            process,
            job,
            id: info.dwProcessId,
        },
        Box::new(File::from(answers)),
        Box::new(File::from(commands)),
    ))
}

impl Child {
    pub(super) fn id(&self) -> u32 {
        self.id
    }

    pub(super) fn has_exited(&mut self) -> bool {
        // SAFETY: a valid handle, not waited for.
        (unsafe { WaitForSingleObject(raw(&self.process), 0) }) == WAIT_OBJECT_0
    }

    /// Kills the browser and every process it started.
    pub(super) fn kill(&mut self) {
        // SAFETY: valid handles.
        unsafe {
            TerminateJobObject(raw(&self.job), 1);
            WaitForSingleObject(raw(&self.process), 2000);
        }
    }

    pub(super) fn complaints(&self) -> String {
        String::new()
    }
}

/// Calls `end_all` when the console ends the program: Ctrl+Break, or the window closing.
pub(super) fn on_exit(end_all: fn()) {
    static ONCE: Once = Once::new();
    static END: OnceLock<fn()> = OnceLock::new();

    /// Windows calls this on a thread of its own. Answering 0 passes the signal on.
    unsafe extern "system" fn handler(_signal: u32) -> i32 {
        if let Some(end) = END.get() {
            end();
        }
        0
    }

    ONCE.call_once(|| {
        let _ = END.set(end_all);
        // SAFETY: `handler` has the signature Windows expects and lives as long as the program.
        unsafe { SetConsoleCtrlHandler(Some(handler), 1) };
    });
}

/// Whether there is a process with this number.
pub(crate) fn alive(process: u32) -> bool {
    // SAFETY: no pointers.
    let Ok(handle) = owned(unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, process) })
    else {
        return false;
    };
    let mut code = 0;
    // SAFETY: a valid handle and a place for the result.
    let ok = unsafe { GetExitCodeProcess(raw(&handle), &mut code) };
    ok != 0 && code == STILL_ACTIVE as u32
}

#[cfg(test)]
mod tests {
    use super::*;

    fn quoted(argument: &str) -> String {
        let mut line = Vec::new();
        quote(&mut line, OsStr::new(argument));
        String::from_utf16(&line).unwrap()
    }

    #[test]
    fn the_environment_is_ours_with_the_new_variables() {
        let ours = [("b", "2"), ("Dumps", "old"), ("A", "1")]
            .map(|(name, value)| (OsString::from(name), OsString::from(value)));
        let block = environment(ours.into_iter(), &[("DUMPS", r"C:\new".into())]);
        assert_eq!(
            String::from_utf16(&block).unwrap(),
            "A=1\0b=2\0DUMPS=C:\\new\0\0"
        );
    }

    #[test]
    fn arguments_are_quoted_for_the_c_runtime() {
        assert_eq!(quoted("plain"), r#""plain""#);
        assert_eq!(quoted(r"C:\a b\"), r#""C:\a b\\""#);
        assert_eq!(quoted(r#"say "hi""#), r#""say \"hi\"""#);
        assert_eq!(quoted(r#"a\"b"#), r#""a\\\"b""#);
    }
}
