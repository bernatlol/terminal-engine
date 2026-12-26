//! A terminal that gives programs a pipe, as mintty does: it is taken for a terminal, but what was
//! typed before a question cannot be thrown away through it, so nothing is asked there.

#![cfg(windows)]

use std::fs::{File, OpenOptions};
use std::io::{IsTerminal, Read, Write};
use std::os::windows::io::{FromRawHandle, OwnedHandle};
use std::path::PathBuf;
use std::process::{Command, Stdio};

use windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE;
use windows_sys::Win32::Storage::FileSystem::PIPE_ACCESS_DUPLEX;
use windows_sys::Win32::System::Pipes::{CreateNamedPipeW, PIPE_TYPE_BYTE};

/// The two ends of a pipe named as those of a pseudo terminal of MSYS are: ours, then the one that
/// the program is given.
fn pipe(number: u32) -> (File, File) {
    let name = format!(
        r"\\.\pipe\msys-{:016x}-pty{number}-from-master",
        std::process::id()
    );
    let wide: Vec<u16> = name.encode_utf16().chain([0]).collect();
    // SAFETY: a name that ends in a zero, and no security attributes.
    let server = unsafe {
        CreateNamedPipeW(
            wide.as_ptr(),
            PIPE_ACCESS_DUPLEX,
            PIPE_TYPE_BYTE,
            1,
            1 << 16,
            1 << 16,
            0,
            std::ptr::null(),
        )
    };
    assert_ne!(server, INVALID_HANDLE_VALUE, "a pipe is made");
    // SAFETY: a handle that was just made, and is owned by nothing else.
    let server = File::from(unsafe { OwnedHandle::from_raw_handle(server) });
    let client = OpenOptions::new()
        .read(true)
        .write(true)
        .open(&name)
        .expect("the other end");
    (server, client)
}

#[test]
fn nothing_is_asked_through_the_pipes_of_mintty() {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("mintty");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("game")).expect("a folder");
    std::fs::write(
        dir.join("game/tern.toml"),
        "[permissions]\nnative_plugins = true\n",
    )
    .expect("a file");
    std::fs::create_dir(dir.join("game/plugins")).expect("a folder");
    std::fs::write(dir.join("game/plugins/x.dll"), "not a library").expect("a file");
    std::fs::write(
        dir.join("game/main.tern"),
        "import te_tern\n\
         try:\n\
         \x20   open('../out.txt', 'w').write('x')\n\
         \x20   print('let', 'in')\n\
         except PermissionError:\n\
         \x20   print('kept', 'out')\n\
         try:\n\
         \x20   te_tern.load_plugin('x')\n\
         except PermissionError:\n\
         \x20   print('nothing', 'loaded')\n",
    )
    .expect("a script");

    let (mut typed, input) = pipe(0);
    let (mut shown, errors) = pipe(1);
    assert!(input.is_terminal(), "the pipe is taken for a terminal");
    // Waiting in the pipe before anything is asked.
    typed.write_all(b"a\r\n").expect("typed");
    let mut command = Command::new(env!("CARGO_BIN_EXE_tern"));
    command
        .args(["run", "main.tern"])
        .current_dir(dir.join("game"))
        .env("TERN_DATA_DIR", dir.join("data"))
        .stdin(Stdio::from(input))
        .stdout(Stdio::piped())
        .stderr(Stdio::from(errors));
    let child = command.spawn().expect("tern starts");
    // The last ends of ours that the program has, so that reading ends when it does.
    drop(command);
    let said = std::thread::spawn(move || {
        let mut said = Vec::new();
        // It ends with an error once the program has closed its end.
        let _ = shown.read_to_end(&mut said);
        String::from_utf8_lossy(&said).into_owned()
    });
    let output = child.wait_with_output().expect("it ends");
    let said = said.join().expect("read");
    let printed = String::from_utf8_lossy(&output.stdout);
    assert!(printed.contains("kept out"), "{printed:?} {said:?}");
    assert!(printed.contains("nothing loaded"), "{printed:?} {said:?}");
    // Neither question: about the file, nor about the plugin.
    assert_eq!(said.matches("gives programs a pipe").count(), 2, "{said:?}");
    assert!(!said.contains("Allow?"), "{said:?}");
    assert!(!said.contains("to refuse:"), "{said:?}");
    assert!(!dir.join("out.txt").exists());
    assert!(!dir.join("data/permissions.toml").exists());
}
