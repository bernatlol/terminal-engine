//! Files that declare enormous sizes. A decoder that believes one asks for gigabytes, and a failed
//! allocation aborts the program without restoring the terminal. These check both that such a file
//! is handled and that no large request is made on the way.

mod common;

use std::alloc::{GlobalAlloc, Layout, System};
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};

use common::wav;
use te_audio::{Audio, Sound};

/// Remembers the largest request made of the allocator.
struct Watched;

static LARGEST: AtomicUsize = AtomicUsize::new(0);

// SAFETY: every request is passed on to the system allocator as it came.
unsafe impl GlobalAlloc for Watched {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        LARGEST.fetch_max(layout.size(), Ordering::Relaxed);
        unsafe { System.alloc(layout) }
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        LARGEST.fetch_max(layout.size(), Ordering::Relaxed);
        unsafe { System.alloc_zeroed(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        LARGEST.fetch_max(size, Ordering::Relaxed);
        unsafe { System.realloc(ptr, layout, size) }
    }
}

#[global_allocator]
static ALLOCATOR: Watched = Watched;

/// Far more than these files of a few KB can need, far less than what they declare.
const PLENTY: usize = 64 << 20;
const HUGE: u32 = 0xFFFF_FF00;

fn data(name: &str) -> Vec<u8> {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/data")
        .join(name);
    std::fs::read(path).unwrap()
}

fn crc(bytes: &[u8]) -> u32 {
    bytes.iter().fold(0, |mut c, &b| {
        c ^= u32::from(b) << 24;
        for _ in 0..8 {
            c = (c << 1) ^ if c >> 31 == 1 { 0x04C1_1DB7 } else { 0 };
        }
        c
    })
}

/// An Ogg page as it is in a file.
#[derive(Clone)]
struct Page {
    header: Vec<u8>,
    body: Vec<u8>,
}

impl Page {
    fn new(flags: u8, serial: u32, sequence: u32, packets: &[&[u8]]) -> Self {
        let mut header = b"OggS\0".to_vec();
        header.push(flags);
        header.extend(0u64.to_le_bytes());
        header.extend(serial.to_le_bytes());
        header.extend(sequence.to_le_bytes());
        header.extend([0; 4]);
        let mut lacing = Vec::new();
        for packet in packets {
            lacing.extend(std::iter::repeat_n(255, packet.len() / 255));
            lacing.push((packet.len() % 255) as u8);
        }
        header.push(lacing.len() as u8);
        header.extend(lacing);
        Self {
            header,
            body: packets.concat(),
        }
    }

    fn packets(&self) -> Vec<Vec<u8>> {
        let mut at = 0;
        let mut packets = Vec::new();
        let mut packet = Vec::new();
        for &len in &self.header[27..] {
            packet.extend_from_slice(&self.body[at..at + usize::from(len)]);
            at += usize::from(len);
            if len < 255 {
                packets.push(std::mem::take(&mut packet));
            }
        }
        assert!(packet.is_empty(), "a packet goes on to the next page");
        packets
    }

    fn serial(&self) -> u32 {
        u32::from_le_bytes(self.header[14..18].try_into().unwrap())
    }

    fn bytes(&self) -> Vec<u8> {
        let mut out = [&self.header[..], &self.body].concat();
        out[22..26].fill(0);
        let sum = crc(&out);
        out[22..26].copy_from_slice(&sum.to_le_bytes());
        out
    }
}

fn pages(mut bytes: &[u8]) -> Vec<Page> {
    let mut pages = Vec::new();
    while bytes.len() >= 27 {
        let header = 27 + usize::from(bytes[26]);
        let body: usize = bytes[27..header].iter().map(|&l| usize::from(l)).sum();
        pages.push(Page {
            header: bytes[..header].to_vec(),
            body: bytes[header..header + body].to_vec(),
        });
        bytes = &bytes[header + body..];
    }
    pages
}

fn join(pages: &[Page]) -> Vec<u8> {
    pages.iter().flat_map(Page::bytes).collect()
}

/// A Vorbis comment header whose one comment says it is enormous.
fn huge_comment() -> Vec<u8> {
    let mut packet = b"\x03vorbis".to_vec();
    packet.extend(0u32.to_le_bytes());
    packet.extend(1u32.to_le_bytes());
    packet.extend(HUGE.to_le_bytes());
    packet.push(1);
    packet
}

/// `tone.ogg` with its comment or setup header replaced. The first page holds the identification
/// header and the second the other two.
fn ogg_with_header(kind: u8, replacement: &[u8]) -> Vec<u8> {
    let mut pages = pages(&data("tone.ogg"));
    let mut packets = pages[1].packets();
    let packet = packets.iter_mut().find(|p| p[0] == kind).unwrap();
    *packet = replacement.to_vec();
    let packets: Vec<&[u8]> = packets.iter().map(Vec::as_slice).collect();
    let serial = pages[1].serial();
    pages[1] = Page::new(0, serial, 1, &packets);
    join(&pages)
}

/// Bits from the low end of each byte, as Vorbis writes them.
#[derive(Default)]
struct Bits {
    bytes: Vec<u8>,
    len: usize,
}

impl Bits {
    fn put(&mut self, value: u32, bits: u32) {
        for i in 0..bits {
            if self.len.is_multiple_of(8) {
                self.bytes.push(0);
            }
            *self.bytes.last_mut().unwrap() |= (((value >> i) & 1) as u8) << (self.len % 8);
            self.len += 1;
        }
    }
}

/// A setup header of a few bytes whose one codebook has 2^23 entries of `dimensions` values each.
fn huge_codebook(dimensions: u32) -> Vec<u8> {
    let mut bits = Bits::default();
    bits.put(0, 8); // one codebook
    bits.put(0x56_4342, 24);
    bits.put(dimensions, 16);
    bits.put(1 << 23, 24);
    bits.put(1, 1); // lengths in order: all 23 bits long
    bits.put(22, 5);
    bits.put(1 << 23, 24);
    bits.put(1, 4); // a table of dimensions times entries values
    bits.put(0, 32);
    bits.put(0, 32);
    bits.put(0, 4);
    bits.put(0, 1);
    bits.put(0, 32);
    [&b"\x05vorbis"[..], &bits.bytes].concat()
}

/// A FLAC with one more metadata block, of the given type, before the audio.
fn flac_with_block(kind: u8, body: &[u8]) -> Vec<u8> {
    let file = data("tone.flac");
    // "fLaC", a 4-byte block header and the 34 bytes of STREAMINFO.
    let mut out = file[..42].to_vec();
    out[4] &= 0x7F;
    out.push(kind);
    out.extend(&(body.len() as u32).to_be_bytes()[1..]);
    out.extend(body);
    // Whatever followed STREAMINFO, blocks and audio, stays.
    let mut rest = file[42..].to_vec();
    if file[4] & 0x80 != 0 {
        let at = out.len() - body.len() - 4;
        out[at] |= 0x80;
    }
    out.append(&mut rest);
    out
}

/// A WAV with a chunk between `fmt ` and `data`.
fn wav_with_chunk(tag: &[u8; 4], body: &[u8]) -> Vec<u8> {
    let plain = wav(8000, 1, &[16384; 64]);
    let mut out = plain[..36].to_vec();
    out.extend(tag);
    out.extend((body.len() as u32).to_le_bytes());
    out.extend(body);
    out.extend(&plain[36..]);
    let riff = (out.len() - 8) as u32;
    out[4..8].copy_from_slice(&riff.to_le_bytes());
    out
}

fn huge_info() -> Vec<u8> {
    let mut list = b"INFOINAM".to_vec();
    list.extend(HUGE.to_le_bytes());
    list.extend([0; 8]);
    // The length of the list must cover what its chunk declares, so it is huge as well.
    let mut file = wav_with_chunk(b"LIST", &list);
    file[40..44].copy_from_slice(&u32::MAX.to_le_bytes());
    file[4..8].copy_from_slice(&u32::MAX.to_le_bytes());
    file
}

fn picture(mime_length: u32) -> Vec<u8> {
    let mut body = 3u32.to_be_bytes().to_vec();
    body.extend(mime_length.to_be_bytes());
    body.extend([0; 24]);
    body
}

fn comment_block() -> Vec<u8> {
    huge_comment()[7..19].to_vec()
}

fn hostile_files() -> Vec<(&'static str, Vec<u8>)> {
    let ogg = data("tone.ogg");
    let first = pages(&ogg);
    let serial = first[0].serial();

    // A second stream after the first, with its own headers.
    let mut chained = first.clone();
    let mut again = first[..2].to_vec();
    for page in &mut again {
        page.header[14..18].copy_from_slice(&(serial ^ 1).to_le_bytes());
    }
    let packets = again[1].packets();
    again[1] = Page::new(0, serial ^ 1, 1, &[&huge_comment(), &packets[1]]);
    chained.extend(again);

    // A comment header in the middle of the sound.
    let mut late = first.clone();
    let end = late.len() - 1;
    let sequence = end as u32;
    late.insert(end, Page::new(0, serial, sequence, &[&huge_comment()]));

    let mut tagged = b"ID3\x04\0\0\0\0\0\x0A".to_vec();
    tagged.extend([0; 10]);
    tagged.extend(flac_with_block(6, &picture(HUGE)));

    vec![
        ("ogg comment", ogg_with_header(3, &huge_comment())),
        ("ogg chained", join(&chained)),
        ("ogg late comment", join(&late)),
        ("ogg codebook", ogg_with_header(5, &huge_codebook(31))),
        ("flac picture", flac_with_block(6, &picture(HUGE))),
        ("flac comment", flac_with_block(4, &comment_block())),
        ("flac after a tag", tagged),
        ("wav info", huge_info()),
    ]
}

/// One test, so that nothing else is allocating while it looks.
#[test]
fn declared_sizes_are_not_believed() {
    // What the files are made from decodes, so they reach the part that was changed.
    assert!(Sound::from_bytes(data("tone.ogg")).is_ok());
    let audio = Audio::offline(8000);
    let mut out = vec![0.0; 16_000];
    for (name, bytes) in hostile_files() {
        LARGEST.store(0, Ordering::Relaxed);
        if let Ok(sound) = Sound::from_bytes(bytes.clone()) {
            sound.play(&audio);
        }
        let _ = audio.music().play_bytes(bytes.into(), true, 0.0);
        audio.render(&mut out);
        let largest = LARGEST.load(Ordering::Relaxed);
        assert!(largest < PLENTY, "{name}: asked for {largest} bytes");
    }
}

fn frames(bytes: Vec<u8>) -> Vec<f32> {
    let sound = Sound::from_bytes(bytes).unwrap();
    let audio = Audio::offline(22_050);
    sound.play(&audio);
    let mut out = vec![0.0; 16_000];
    audio.render(&mut out);
    out
}

/// What is taken out before decoding is not part of the sound: with it or without, the samples are
/// the same.
#[test]
fn tags_and_pictures_do_not_change_the_sound() {
    let tag = [&b"ID3\x04\0\0\0\0\x07\x68"[..], &[0x55; 1000]].concat();

    let mut comment = b"\x03vorbis".to_vec();
    comment.extend(3u32.to_le_bytes());
    comment.extend(b"abc");
    comment.extend(1u32.to_le_bytes());
    comment.extend(9006u32.to_le_bytes());
    comment.extend(b"TITLE=");
    comment.extend([b'x'; 9000]);
    comment.push(1);
    let ogg = data("tone.ogg");
    let plain = frames(ogg.clone());
    assert!(plain.iter().any(|&s| s != 0.0));
    assert!(frames(ogg_with_header(3, &comment)) == plain, "ogg comment");
    assert!(
        frames([&tag[..], &ogg].concat()) == plain,
        "ogg after a tag"
    );
    // A comment header long enough to need several pages.
    let mut pages = pages(&ogg);
    let serial = pages[1].serial();
    let setup = pages[1].packets().pop().unwrap();
    comment.extend(vec![b'y'; 100_000]);
    let pieces: Vec<&[u8]> = comment.chunks(255 * 200).collect();
    let mut split = vec![pages[0].clone()];
    for (i, piece) in pieces.iter().enumerate() {
        let mut page = Page::new(u8::from(i > 0), serial, 1 + i as u32, &[piece]);
        if i + 1 < pieces.len() {
            // The packet goes on: no closing length of zero.
            assert_eq!(page.header.pop(), Some(0));
            page.header[26] -= 1;
        }
        split.push(page);
    }
    split.push(Page::new(0, serial, 1 + pieces.len() as u32, &[&setup]));
    for (i, mut page) in pages.split_off(2).into_iter().enumerate() {
        let number = (2 + pieces.len() + i) as u32;
        page.header[18..22].copy_from_slice(&number.to_le_bytes());
        split.push(page);
    }
    assert!(frames(join(&split)) == plain, "ogg comment over pages");

    let flac = data("tone.flac");
    let plain = frames(flac.clone());
    let mut picture = 3u32.to_be_bytes().to_vec();
    picture.extend(9u32.to_be_bytes());
    picture.extend(b"image/png");
    picture.extend([0; 20]);
    picture.extend(5000u32.to_be_bytes());
    picture.extend([7; 5000]);
    assert!(
        frames(flac_with_block(6, &picture)) == plain,
        "flac picture"
    );
    assert!(
        frames([&tag[..], &flac].concat()) == plain,
        "flac after a tag"
    );

    let plain = frames(wav(8000, 1, &[16384; 64]));
    let info = b"INFOINAM\x04\0\0\0abc\0";
    assert!(
        frames(wav_with_chunk(b"LIST", info)) == plain,
        "wav with a list"
    );
    assert!(
        frames(wav_with_chunk(b"odd ", b"abc\0")) == plain,
        "wav with a chunk"
    );

    let mp3 = data("tone.mp3");
    let plain = frames(mp3.clone());
    assert!(
        frames([&tag[..], &mp3].concat()) == plain,
        "mp3 after a tag"
    );
    assert!(
        frames([&[0; 700][..], &mp3].concat()) == plain,
        "mp3 after padding"
    );
}
