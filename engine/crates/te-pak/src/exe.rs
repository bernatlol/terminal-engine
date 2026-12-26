//! The layout of a standalone program: the runtime, and after it
//!
//! ```text
//! header (16 bytes) | the pak | length of the pak (8 bytes, little endian) | footer (16 bytes)
//! ```
//!
//! Systems run the program and pay no attention to what follows it. The footer is found from the end
//! of the file; the header is what tells a program that was cut short (a download that stopped half
//! way) from the bare runtime.

use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::Path;

const MARK: usize = 16;
const TAIL: u64 = 8 + MARK as u64;

/// The two marks are kept scrambled, so that the runtime itself does not hold them.
fn mark(scrambled: [u8; MARK]) -> [u8; MARK] {
    let key = std::hint::black_box(0x5a);
    scrambled.map(|byte| byte ^ key)
}

fn header() -> [u8; MARK] {
    // "\0TERN-GAME-PAK1\n"
    mark([
        0x5a, 0x0e, 0x1f, 0x08, 0x14, 0x77, 0x1d, 0x1b, 0x17, 0x1f, 0x77, 0x0a, 0x1b, 0x11, 0x6b,
        0x50,
    ])
}

fn footer() -> [u8; MARK] {
    // "\0TERN-GAME-END1\n"
    mark([
        0x5a, 0x0e, 0x1f, 0x08, 0x14, 0x77, 0x1d, 0x1b, 0x17, 0x1f, 0x77, 0x1f, 0x14, 0x1e, 0x6b,
        0x50,
    ])
}

/// What follows the runtime in a file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Payload {
    /// Nothing that this knows of.
    None,
    /// A pak, at these bytes of the file.
    Pak { start: u64, len: u64 },
    /// A pak that is not all there.
    Damaged,
}

/// Looks at the end of a file for a pak.
pub fn find(file: &Path) -> io::Result<Payload> {
    let mut file = File::open(file)?;
    let total = file.seek(SeekFrom::End(0))?;
    if total < TAIL {
        return Ok(Payload::None);
    }
    let mut tail = [0; TAIL as usize];
    file.seek(SeekFrom::Start(total - TAIL))?;
    file.read_exact(&mut tail)?;
    if tail[8..] != footer() {
        return Ok(Payload::None);
    }
    let mut len = [0; 8];
    len.copy_from_slice(&tail[..8]);
    let len = u64::from_le_bytes(len);
    let Some(start) = (total - TAIL)
        .checked_sub(len)
        .filter(|&s| s >= MARK as u64)
    else {
        return Ok(Payload::Damaged);
    };
    let mut mark = [0; MARK];
    file.seek(SeekFrom::Start(start - MARK as u64))?;
    file.read_exact(&mut mark)?;
    Ok(if mark == header() {
        Payload::Pak { start, len }
    } else {
        Payload::Damaged
    })
}

/// Whether the header is anywhere in a file: with [`Payload::None`], a program that was cut short.
/// It reads the whole file.
pub fn was_cut(file: &Path) -> io::Result<bool> {
    let bytes = std::fs::read(file)?;
    let mark = header();
    Ok(bytes.windows(MARK).any(|window| window == mark))
}

/// The length of the runtime at the start of `program`: all of it, unless a pak follows.
pub fn runtime_len(program: &Path) -> io::Result<u64> {
    match find(program)? {
        Payload::None => Ok(std::fs::metadata(program)?.len()),
        Payload::Pak { start, .. } => Ok(start - MARK as u64),
        Payload::Damaged => Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "it carries a game that is not all there",
        )),
    }
}

/// Writes a standalone program.
pub fn write(out: &mut impl Write, runtime: &[u8], pak: &[u8]) -> io::Result<()> {
    out.write_all(runtime)?;
    out.write_all(&header())?;
    out.write_all(pak)?;
    out.write_all(&(pak.len() as u64).to_le_bytes())?;
    out.write_all(&footer())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_pak_of_a_program_is_found_and_a_cut_one_is_told() {
        assert_eq!(&header(), b"\0TERN-GAME-PAK1\n");
        assert_eq!(&footer(), b"\0TERN-GAME-END1\n");
        let path = std::env::temp_dir().join(format!("te-pak-exe-{}", std::process::id()));
        let at = |bytes: &[u8]| {
            std::fs::write(&path, bytes).unwrap();
            find(&path).unwrap()
        };
        let mut program = Vec::new();
        write(&mut program, b"the runtime", b"the pak").unwrap();
        let start = 11 + 16;
        assert_eq!(at(&program), Payload::Pak { start, len: 7 });
        assert_eq!(runtime_len(&path).unwrap(), 11);
        assert!(was_cut(&path).unwrap());

        assert_eq!(at(&program[..program.len() - 1]), Payload::None);
        assert!(was_cut(&path).unwrap());
        assert_eq!(at(b"the runtime"), Payload::None);
        assert!(!was_cut(&path).unwrap());
        assert_eq!(runtime_len(&path).unwrap(), 11);
        assert_eq!(at(b""), Payload::None);

        // A piece missing in the middle, and a length that cannot be.
        let mut shorter = program.clone();
        shorter.remove(start as usize + 2);
        assert_eq!(at(&shorter), Payload::Damaged);
        let mut wrong = program.clone();
        let tail = wrong.len() - 24;
        wrong[tail..tail + 8].copy_from_slice(&u64::MAX.to_le_bytes());
        assert_eq!(at(&wrong), Payload::Damaged);
        assert!(runtime_len(&path).is_err());
        std::fs::remove_file(path).unwrap();
    }
}
