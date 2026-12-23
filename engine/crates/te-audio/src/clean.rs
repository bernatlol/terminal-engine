//! Cuts a sound file down to what decoding it needs, before a decoder sees it.
//!
//! The decoders take the sizes a file declares at their word: a few damaged bytes make them ask for
//! gigabytes, and a failed allocation aborts the program, which leaves the terminal as it was being
//! used. So tags and pictures are left out, and the one table of sizes that decoding does need (the
//! Vorbis codebooks) is checked. What comes out starts where its format starts, so that a decoder
//! does not go looking for another format further in.

use crate::AudioError;

/// Largest sum, over the codebooks of a Vorbis file, of entries times dimensions. The files of the
/// usual encoders stay twenty times under it.
const MAX_CODEBOOK_VALUES: u64 = 1 << 22;
/// How far into a file the first frame of an MP3 is looked for.
const MP3_SEARCH: usize = 1 << 20;

/// A file as a decoder may have it.
pub(crate) struct Cleaned {
    pub(crate) bytes: Vec<u8>,
    /// How many frames of what is decoded are sound, when the file says so. Only an Ogg does here.
    pub(crate) frames: Option<usize>,
}

/// Cuts a file down. Nothing in it grows.
pub(crate) fn clean(mut bytes: Vec<u8>) -> Result<Cleaned, AudioError> {
    // Tags written before the sound, of any format.
    let mut start = 0;
    while let Some(tag) = id3_length(&bytes[start..]) {
        start = start.saturating_add(tag).min(bytes.len());
    }
    bytes.drain(..start);
    let whole = |bytes| {
        Some(Cleaned {
            bytes,
            frames: None,
        })
    };
    let cleaned = if bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WAVE") {
        wav(bytes).and_then(whole)
    } else if bytes.starts_with(b"fLaC") {
        flac(bytes).and_then(whole)
    } else if bytes.starts_with(b"OggS") {
        ogg(bytes)
    } else {
        mp3(bytes).and_then(whole)
    };
    cleaned.ok_or_else(|| AudioError::new("not a sound this engine reads, or a damaged one"))
}

fn u32_le(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(
        bytes.get(at..at.checked_add(4)?)?.try_into().ok()?,
    ))
}

/// Length of the ID3v2 tag that `bytes` start with.
fn id3_length(bytes: &[u8]) -> Option<usize> {
    let header = bytes.get(..10)?;
    if !header.starts_with(b"ID3") {
        return None;
    }
    let size = header[6..]
        .iter()
        .fold(0, |size, &b| (size << 7) | usize::from(b & 0x7F));
    let footer = if header[5] & 0x10 != 0 { 10 } else { 0 };
    Some(10 + size + footer)
}

/// A WAV with its format and its samples, and none of the other chunks.
fn wav(mut bytes: Vec<u8>) -> Option<Vec<u8>> {
    let mut at = 12;
    let mut format: Option<Vec<u8>> = None;
    let declared = loop {
        let length = u32_le(&bytes, at + 4)?;
        let body = at + 8;
        match &bytes[at..at + 4] {
            b"data" => break length,
            b"fmt " => {
                // The longest layout there is takes 40 bytes.
                let end = body.checked_add((length as usize).min(40))?;
                format = Some(bytes.get(body..end)?.to_vec());
            }
            _ => {}
        }
        // Chunks start at even places.
        at = body
            .checked_add(length as usize)?
            .checked_add(length as usize & 1)?;
    };
    let mut format = format?;
    match u16::from_le_bytes(format.get(..2)?.try_into().ok()?) {
        // PCM, floating point and the extensible layout.
        1 | 3 | 0xFFFE => {}
        // A-law and mu-law: extra bytes declared here would be skipped past the end of the chunk.
        6 | 7 => {
            if let Some(extra) = format.get_mut(16..18) {
                extra.fill(0);
            }
        }
        _ => return None,
    }
    let data = at + 8;
    bytes.truncate(data.saturating_add(declared as usize));
    let padded = format.len() + (format.len() & 1);
    // A length of all ones is a file written without knowing how long it would be.
    let riff = if declared == u32::MAX {
        u32::MAX
    } else {
        declared.saturating_add(4 + 8 + padded as u32 + 8)
    };
    let mut head = b"RIFF".to_vec();
    head.extend(riff.to_le_bytes());
    head.extend(b"WAVEfmt ");
    head.extend((format.len() as u32).to_le_bytes());
    head.extend(&format);
    head.resize(20 + padded, 0);
    head.extend(b"data");
    head.extend(declared.to_le_bytes());
    bytes.splice(..data, head);
    Some(bytes)
}

/// A FLAC with the description of its stream and its audio, and no other metadata.
fn flac(mut bytes: Vec<u8>) -> Option<Vec<u8>> {
    // STREAMINFO comes first and has 34 bytes.
    let header = bytes.get(4..8)?;
    if header[0] & 0x7F != 0 || header[1..] != [0, 0, 34] {
        return None;
    }
    let info = bytes.get(8..42)?.to_vec();
    let mut at = 4;
    loop {
        let header = bytes.get(at..at + 4)?;
        let length = header[1..]
            .iter()
            .fold(0, |n, &b| (n << 8) | usize::from(b));
        let last = header[0] & 0x80 != 0;
        at += 4 + length;
        if last {
            break;
        }
    }
    if at > bytes.len() {
        return None;
    }
    let mut head = b"fLaC\x80\0\0\x22".to_vec();
    head.extend(info);
    bytes.splice(..at, head);
    Some(bytes)
}

/// Length and place of the parts of an Ogg page.
struct Page {
    /// Bytes before the body.
    header: usize,
    len: usize,
}

impl Page {
    /// The page that `bytes` start with, if a whole one is there.
    fn at(bytes: &[u8]) -> Option<Page> {
        let fixed = bytes.get(..27)?;
        if !fixed.starts_with(b"OggS\0") || fixed[5] > 7 {
            return None;
        }
        let header = 27 + usize::from(fixed[26]);
        let body: usize = bytes.get(27..header)?.iter().map(|&n| usize::from(n)).sum();
        let len = header + body;
        (len <= bytes.len()).then_some(Page { header, len })
    }
}

const fn crc_table() -> [u32; 256] {
    let mut table = [0; 256];
    let mut i = 0;
    while i < 256 {
        let mut c = (i as u32) << 24;
        let mut bit = 0;
        while bit < 8 {
            c = (c << 1) ^ if c >> 31 == 1 { 0x04C1_1DB7 } else { 0 };
            bit += 1;
        }
        table[i] = c;
        i += 1;
    }
    table
}

static CRC: [u32; 256] = crc_table();

/// The checksum of a page, which is worked out with its own place filled with zeros.
fn page_crc(page: &[u8]) -> u32 {
    page.iter().enumerate().fold(0, |crc, (i, &b)| {
        let b = if (22..26).contains(&i) { 0 } else { b };
        (crc << 8) ^ CRC[usize::from((crc >> 24) as u8 ^ b)]
    })
}

/// The pages of the first Vorbis stream of an Ogg, with an empty comment header. Pages that are
/// damaged, other streams and streams chained after the first are left out.
///
/// The granule position of the last page is the length of the stream: what is decoded after it is
/// padding of the encoder. The decoder does not cut it when all the sound is in one page.
fn ogg(mut bytes: Vec<u8>) -> Option<Cleaned> {
    let mut serial = None;
    // Header packets begun: identification, comment and setup.
    let mut headers = 0;
    let mut setup = Vec::new();
    let mut checked = false;
    // Whether the last packet goes on in the next page.
    let mut open = false;
    let mut sequence = 0u32;
    // The granule position of the last page that has one, and the length declared at the end.
    let mut reached = 0u64;
    let mut frames = None;
    let (mut at, mut kept) = (0, 0);
    while let Some(found) = bytes[at..].windows(4).position(|w| w == b"OggS") {
        at += found;
        let Some(page) = Page::at(&bytes[at..]) else {
            at += 1;
            continue;
        };
        let whole = at..at + page.len;
        let raw = &bytes[whole.clone()];
        if u32_le(raw, 22) != Some(page_crc(raw)) {
            at = whole.end;
            continue;
        }
        let flags = raw[5];
        let (continued, first) = (flags & 1 != 0, flags & 2 != 0);
        let this = u32_le(raw, 14)?;
        let number = u32_le(raw, 18)?;
        match serial {
            None => {
                // The streams of a file all begin before any of them goes on.
                if !first {
                    return None;
                }
                if !raw[page.header..].starts_with(b"\x01vorbis") {
                    at = whole.end;
                    continue;
                }
                serial = Some(this);
            }
            Some(serial) if serial != this => {
                at = whole.end;
                continue;
            }
            // The same stream begins again.
            Some(_) if first => break,
            Some(_) => {}
        }
        // The headers must be whole: a decoder drops a packet with a piece missing.
        if !checked && (continued != open || headers > 0 && number != sequence.wrapping_add(1)) {
            return None;
        }
        sequence = number;
        // All ones: no packet ends in this page.
        let granule = u64::from_le_bytes(raw.get(6..14)?.try_into().ok()?);
        if granule != u64::MAX {
            // A last page that declares less than an earlier one, or nothing, is not believed.
            if flags & 4 != 0 && granule > 0 && granule >= reached {
                frames = usize::try_from(granule).ok();
            }
            reached = granule;
        }

        let lacing = bytes[at + 27..at + page.header].to_vec();
        let mut offset = at + page.header;
        let mut starts = !continued;
        let mut changed = false;
        for (i, &segment) in lacing.iter().enumerate() {
            let segment = usize::from(segment);
            if starts && segment > 0 {
                if headers < 3 {
                    // How much of the packet is in this page.
                    let mut here = 0;
                    for &n in &lacing[i..] {
                        here += usize::from(n);
                        if n < 255 {
                            break;
                        }
                    }
                    let kind = [1, 3, 5][headers];
                    let wanted = if kind == 3 { 15 } else { 7 };
                    if here < wanted
                        || bytes[offset] != kind
                        || &bytes[offset + 1..offset + 7] != b"vorbis"
                    {
                        return None;
                    }
                    if kind == 3 {
                        // No vendor name and no comments.
                        bytes[offset + 7..offset + 15].fill(0);
                        changed = true;
                    }
                    headers += 1;
                } else if bytes[offset] & 1 != 0 {
                    // A header in the middle of the sound would be read as one.
                    bytes[offset] &= !1;
                    changed = true;
                }
            }
            if headers == 3 && !checked {
                setup.extend_from_slice(&bytes[offset..offset + segment]);
                if segment < 255 {
                    check_codebooks(setup.get(7..)?)?;
                    checked = true;
                }
            }
            offset += segment;
            starts = segment < 255;
        }
        open = lacing.last() == Some(&255);

        if changed {
            let crc = page_crc(&bytes[whole.clone()]);
            bytes[at + 22..at + 26].copy_from_slice(&crc.to_le_bytes());
        }
        bytes.copy_within(whole.clone(), kept);
        kept += page.len;
        at = whole.end;
        // The last page of the stream.
        if flags & 4 != 0 {
            break;
        }
    }
    bytes.truncate(kept);
    checked.then_some(Cleaned { bytes, frames })
}

/// Bits read from the low end of each byte, as Vorbis writes them.
struct Bits<'a> {
    bytes: &'a [u8],
    at: u64,
}

impl Bits<'_> {
    fn read(&mut self, bits: u32) -> Option<u32> {
        let mut value = 0;
        for i in 0..bits {
            let byte = self.bytes.get((self.at / 8) as usize)?;
            value |= u32::from((byte >> (self.at % 8)) & 1) << i;
            self.at += 1;
        }
        Some(value)
    }

    fn skip(&mut self, bits: u64) -> Option<()> {
        self.at += bits;
        (self.at <= self.bytes.len() as u64 * 8).then_some(())
    }
}

/// Reads the codebooks, which open the setup header (Vorbis I specification, section 3.2.1), and
/// refuses the ones that would take too much memory.
fn check_codebooks(setup: &[u8]) -> Option<()> {
    let mut bits = Bits {
        bytes: setup,
        at: 0,
    };
    let mut values = 0u64;
    for _ in 0..=bits.read(8)? {
        if bits.read(24)? != 0x56_4342 {
            return None;
        }
        let dimensions = bits.read(16)?;
        let entries = bits.read(24)?;
        values += u64::from(dimensions) * u64::from(entries);
        if dimensions == 0 || values > MAX_CODEBOOK_VALUES {
            return None;
        }
        if bits.read(1)? == 0 {
            let sparse = bits.read(1)? == 1;
            for _ in 0..entries {
                if !sparse || bits.read(1)? == 1 {
                    bits.read(5)?;
                }
            }
        } else {
            // Lengths in order: how many entries have each one.
            bits.read(5)?;
            let mut done = 0;
            loop {
                done += bits.read(u32::BITS - (entries - done).leading_zeros())?;
                if done > entries {
                    return None;
                }
                if done == entries {
                    break;
                }
            }
        }
        match bits.read(4)? {
            0 => {}
            table @ (1 | 2) => {
                bits.skip(32 + 32)?;
                let width = bits.read(4)? + 1;
                bits.read(1)?;
                let count = if table == 2 {
                    entries * dimensions
                } else {
                    // The largest number that, to the power of `dimensions`, is not over `entries`.
                    let mut root = 0u32;
                    while (root + 1)
                        .checked_pow(dimensions)
                        .is_some_and(|p| p <= entries)
                    {
                        root += 1;
                    }
                    root
                };
                bits.skip(u64::from(count) * u64::from(width))?;
            }
            _ => return None,
        }
    }
    Some(())
}

/// Length of the MPEG layer III frame whose header `bytes` start with.
fn mp3_frame(bytes: &[u8]) -> Option<usize> {
    let &[0xFF, second, third, ..] = bytes else {
        return None;
    };
    // The marks of MPEG 1, 2 and 2.5, layer III, with and without a checksum.
    if !matches!(second, 0xFA | 0xFB | 0xF2 | 0xF3 | 0xE2 | 0xE3) {
        return None;
    }
    let version = (second >> 3) & 3;
    let bitrate = usize::from(third >> 4);
    let rate = [44_100, 48_000, 32_000]
        .get(usize::from((third >> 2) & 3))
        .copied()?;
    let kbps: [usize; 15] = if version == 3 {
        [
            0, 32, 40, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320,
        ]
    } else {
        [0, 8, 16, 24, 32, 40, 48, 56, 64, 80, 96, 112, 128, 144, 160]
    };
    let kbps = *kbps.get(bitrate).filter(|&&k| k > 0)?;
    let (samples, divisor) = match version {
        3 => (144, 1),
        2 => (72, 2),
        _ => (72, 4),
    };
    Some(samples * kbps * 1000 / (rate / divisor) + usize::from((third >> 1) & 1))
}

/// An MP3 from its first frame on. A frame counts if another follows it, or the file ends with it.
fn mp3(mut bytes: Vec<u8>) -> Option<Vec<u8>> {
    let start = (0..bytes.len().min(MP3_SEARCH)).find(|&at| {
        mp3_frame(&bytes[at..]).is_some_and(|len| {
            bytes.len() <= at + len + 1 || mp3_frame(&bytes[at + len..]).is_some()
        })
    })?;
    bytes.drain(..start);
    Some(bytes)
}
